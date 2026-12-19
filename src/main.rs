// No console window for release builds; CubeType lives in the tray.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("CubeType types with Windows' SendInput, so it only builds for Windows");

mod autostart;
mod hotkey;
mod icon;
mod install;
mod settings;
mod settings_ui;
mod shortcut;
mod tray;
mod typer;
mod update;

use std::cell::RefCell;
use std::ptr::null;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetClassNameW,
    GetForegroundWindow, GetMessageW, KillTimer, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SW_RESTORE, SetForegroundWindow, SetTimer, ShowWindow,
    TranslateMessage, WM_APP, WM_CLOSE, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};

use hotkey::Hotkey;
use icon::Look;
use settings::Settings;
use tray::{Command, Tray};
use typer::{Outcome, Report};

pub const CLASS_NAME: &str = "cubetype.tray";
const WM_TRAY: u32 = WM_APP + 1;
/// Sent by a second instance, which then quits.
const WM_SECOND: u32 = WM_APP + 2;
/// From the typing thread: `wparam` is the percent typed.
const WM_PROGRESS: u32 = WM_APP + 3;
/// From the typing thread: `wparam` is the `Outcome`'s index in `ALL`.
const WM_FINISHED: u32 = WM_APP + 4;
/// From the settings window: the settings were saved.
pub const WM_RELOAD: u32 = WM_APP + 5;
/// From the settings window: `wparam` 1 to let go of the hotkey while it
/// records a new one, 0 to take it back.
pub const WM_PAUSE_HOTKEY: u32 = WM_APP + 6;
/// From the updater's thread: it has news, for `Updater::poll`.
const WM_UPDATE: u32 = WM_APP + 7;
/// From the settings window: check for an update now.
pub const WM_UPDATE_CHECK: u32 = WM_APP + 8;
/// From the settings window: quit into the downloaded update.
pub const WM_UPDATE_RESTART: u32 = WM_APP + 9;

const COUNTDOWN_TIMER: usize = 1;
/// Checks the settings file for edits.
const WATCH_TIMER: usize = 2;

/// Text longer than this gets a reminder that Escape stops it.
const LONG: usize = 500;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

enum Job {
    Idle,
    /// Seconds left before typing.
    Countdown(u8),
    /// Typing; set it to stop.
    Typing(Arc<AtomicBool>),
}

struct App {
    hwnd: HWND,
    tray: Tray,
    settings: Settings,
    /// The registered hotkey, if it could be.
    hotkey: Option<Hotkey>,
    /// When the settings file was last changed, as it was last read.
    modified: Option<SystemTime>,
    job: Job,
    /// The hotkey was let go of for the settings window to record one.
    paused: bool,
    taskbar_created: u32,
    /// Checks GitHub releases for a newer CubeType; only runs in the
    /// installed copy.
    updater: update::Updater,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app, unless it's not set up yet (or gone), or a Win32
/// call made while it's borrowed sent a message straight back here.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

/// No settings have been saved yet.
fn first_run() -> bool {
    Settings::path().is_some_and(|p| !p.exists())
}

fn modified() -> Option<SystemTime> {
    std::fs::metadata(Settings::path()?).ok()?.modified().ok()
}

impl App {
    fn tip(&self) -> String {
        match self.hotkey {
            Some(h) => format!("CubeType \u{2014} {h} types your clipboard"),
            None => "CubeType \u{2014} click to type your clipboard".into(),
        }
    }

    /// Registers the hotkey from the settings, saying if it can't be.
    fn apply_hotkey(&mut self) {
        Hotkey::unregister(self.hwnd);
        self.hotkey = None;
        if self.paused {
            return;
        }
        match Hotkey::parse(&self.settings.hotkey) {
            Ok(h) if h.register(self.hwnd) => self.hotkey = Some(h),
            Ok(h) => self.tray.balloon(
                "Hotkey in use",
                &format!("{h} is taken by another app. Pick another from Edit settings\u{2026} in the tray menu."),
                true,
            ),
            Err(e) => self.tray.balloon("Hotkey not set", &e, true),
        }
        self.tray.set_tip(self.tip());
    }

    fn pause_hotkey(&mut self, pause: bool) {
        if pause != self.paused {
            self.paused = pause;
            self.apply_hotkey();
        }
    }

    /// Takes the hotkey back if the settings window closed while it was
    /// recording one.
    fn check_paused(&mut self) {
        // SAFETY: a NUL-terminated title.
        let open = !unsafe { FindWindowW(null(), wide(settings_ui::TITLE).as_ptr()) }.is_null();
        if self.paused && !open {
            self.pause_hotkey(false);
        }
    }

    /// Reads the settings again if the file was edited.
    fn reload(&mut self) {
        let now = modified();
        if now == self.modified {
            return;
        }
        self.modified = now;
        let (settings, error) = Settings::load();
        if let Some(e) = error {
            self.tray.balloon("Settings not read", &format!("settings.toml: {e}"), true);
            return;
        }
        let hotkey_changed = settings.hotkey != self.settings.hotkey;
        self.settings = settings;
        if hotkey_changed {
            self.apply_hotkey();
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.settings.save() {
            self.tray.balloon("Settings not saved", &e, true);
        }
        self.modified = modified();
    }

    fn idle(&mut self) {
        self.job = Job::Idle;
        self.tray.set_look(Look::Idle);
        self.tray.set_tip(self.tip());
    }

    /// The hotkey: types straight away, where you are.
    fn hotkey(&mut self) {
        match &self.job {
            Job::Typing(stop) => stop.store(true, Ordering::Relaxed),
            Job::Countdown(_) | Job::Idle => {
                // SAFETY: our own timer; harmless if it isn't running.
                unsafe { KillTimer(self.hwnd, COUNTDOWN_TIMER) };
                typer::mask_menu_key();
                self.begin(self.hotkey.map(|h| h.vk));
            }
        }
    }

    /// The tray: waits for you to click where the text goes, or stops.
    fn countdown(&mut self) {
        match &self.job {
            Job::Typing(stop) => stop.store(true, Ordering::Relaxed),
            Job::Countdown(_) => {
                // SAFETY: our own timer.
                unsafe { KillTimer(self.hwnd, COUNTDOWN_TIMER) };
                self.idle();
            }
            Job::Idle => {
                let n = self.settings.countdown;
                self.job = Job::Countdown(n);
                self.tray.set_look(Look::Countdown(n));
                self.tray.set_tip(format!("CubeType \u{2014} click where the text goes, typing in {n} s"));
                // SAFETY: our own window.
                unsafe { SetTimer(self.hwnd, COUNTDOWN_TIMER, 1000, None) };
            }
        }
    }

    fn tick(&mut self) {
        let Job::Countdown(n) = self.job else { return };
        if n > 1 {
            self.job = Job::Countdown(n - 1);
            self.tray.set_look(Look::Countdown(n - 1));
            self.tray.set_tip(format!("CubeType \u{2014} click where the text goes, typing in {} s", n - 1));
            return;
        }
        // SAFETY: our own timer.
        unsafe { KillTimer(self.hwnd, COUNTDOWN_TIMER) };
        if self.nowhere_to_type() {
            self.idle();
            self.tray.balloon("Nothing typed", "Click where the text should go before the countdown ends.", false);
            return;
        }
        self.begin(None);
    }

    /// Whether what's in front is CubeType's own window or the taskbar,
    /// which is where the tray left it.
    fn nowhere_to_type(&self) -> bool {
        // SAFETY: plain queries.
        let front = unsafe { GetForegroundWindow() };
        if front.is_null() || front == self.hwnd {
            return true;
        }
        let mut class = [0u16; 64];
        // SAFETY: the buffer's length is passed with it.
        let len = unsafe { GetClassNameW(front, class.as_mut_ptr(), class.len() as i32) };
        let class = String::from_utf16_lossy(&class[..len.max(0) as usize]);
        ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "NotifyIconOverflowWindow", "TopLevelWindowForOverflowXamlIsland"]
            .contains(&class.as_str())
    }

    fn begin(&mut self, hotkey_vk: Option<u16>) {
        let Some(text) = typer::clipboard(self.hwnd) else {
            self.idle();
            self.tray.balloon("Nothing to type", "The clipboard has no text in it.", false);
            return;
        };
        let text = typer::normalize(&text);
        if text.len() > LONG {
            self.tray.balloon("Typing", &format!("{} characters. Press Esc to stop.", text.len()), false);
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.job = Job::Typing(stop.clone());
        self.tray.set_look(Look::Typing(0));
        self.tray.set_tip("CubeType \u{2014} typing, Esc to stop".into());
        // HWNDs aren't Send; it's only posted to.
        let hwnd = self.hwnd as isize;
        typer::start(text, self.settings.speed.delay(), hotkey_vk, stop, move |report| {
            let (msg, wparam) = match report {
                Report::Progress(p) => (WM_PROGRESS, usize::from(p)),
                Report::Finished(o) => (WM_FINISHED, Outcome::ALL.iter().position(|x| *x == o).unwrap_or(0)),
            };
            // SAFETY: posting to our window, which outlives typing.
            unsafe { PostMessageW(hwnd as HWND, msg, wparam, 0) };
        });
    }

    fn finished(&mut self, outcome: Outcome) {
        self.idle();
        if outcome == Outcome::WindowChanged {
            self.tray.balloon("Stopped typing", "Another window came to the front.", false);
        }
    }

    /// What the menu shows, as things are now.
    fn menu(&mut self) -> tray::Menu {
        self.reload();
        tray::Menu {
            busy: !matches!(self.job, Job::Idle),
            countdown: self.settings.countdown,
            update: self.updater.ready(),
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Type => self.countdown(),
            Command::Settings => open_settings(&self.tray),
            Command::Update => {
                self.updater.restart();
                self.poll_updates();
            }
            // Hands a downloaded update over to be installed once CubeType
            // has exited.
            Command::Quit => {
                if self.updater.quitting() {
                    close_settings();
                }
                self.quit();
            }
        }
    }

    fn quit(&mut self) {
        if let Job::Typing(stop) = &self.job {
            stop.store(true, Ordering::Relaxed);
        }
        // SAFETY: ends the message loop.
        unsafe { PostQuitMessage(0) };
    }

    /// Picks up what the updater did, shows it to the settings window, and
    /// quits once Rune's helper is ready to start the new version.
    fn poll_updates(&mut self) {
        let handoff = self.updater.poll();
        self.updater.publish(self.hwnd);
        if handoff {
            // It runs from the install folder too, which is about to be
            // swapped; the new version opens it again (`--updated`).
            close_settings();
            self.quit();
        }
    }
}

/// Opens the settings window, in a process of its own, or brings it to the
/// front if it's open.
fn open_settings(tray: &Tray) {
    if focus_settings() {
        return;
    }
    let opened = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--settings").spawn());
    if let Err(e) = opened {
        tray.balloon("Couldn't open the settings", &e.to_string(), true);
    }
}

/// Closes the settings window, if it's open, and waits a moment for it to.
fn close_settings() {
    let title = wide(settings_ui::TITLE);
    // SAFETY: FindWindowW with a NUL-terminated title, and posting to the
    // window it found.
    let find = || unsafe { FindWindowW(null(), title.as_ptr()) };
    let open = find();
    if open.is_null() {
        return;
    }
    // SAFETY: as above.
    unsafe { PostMessageW(open, WM_CLOSE, 0, 0) };
    let start = std::time::Instant::now();
    while !find().is_null() && start.elapsed() < std::time::Duration::from_secs(3) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Brings the settings window to the front, if it's open.
fn focus_settings() -> bool {
    // SAFETY: plain Win32 calls with a NUL-terminated title.
    unsafe {
        let open = FindWindowW(null(), wide(settings_ui::TITLE).as_ptr());
        if !open.is_null() {
            ShowWindow(open, SW_RESTORE);
            SetForegroundWindow(open);
        }
        !open.is_null()
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            match lparam as u32 & 0xffff {
                WM_LBUTTONUP => {
                    with_app(|app| {
                        app.reload();
                        app.countdown();
                    });
                }
                WM_RBUTTONUP => {
                    // The menu runs its own message loop, which comes back
                    // into here, so the app isn't borrowed while it's open.
                    let picked = with_app(App::menu).and_then(|menu| tray::show_menu(hwnd, &menu));
                    if let Some(command) = picked {
                        with_app(|app| app.command(command));
                    }
                }
                _ => {}
            }
            0
        }
        WM_HOTKEY if wparam as i32 == hotkey::ID => {
            with_app(|app| {
                app.reload();
                app.hotkey();
            });
            0
        }
        WM_TIMER => {
            match wparam {
                COUNTDOWN_TIMER => with_app(App::tick),
                WATCH_TIMER => with_app(|app| {
                    app.check_paused();
                    app.reload();
                }),
                _ => None,
            };
            0
        }
        WM_RELOAD => {
            with_app(App::reload);
            0
        }
        WM_PAUSE_HOTKEY => {
            with_app(|app| app.pause_hotkey(wparam != 0));
            0
        }
        WM_UPDATE => {
            with_app(App::poll_updates);
            0
        }
        WM_UPDATE_CHECK => {
            with_app(|app| {
                app.updater.check();
                app.poll_updates();
            });
            0
        }
        WM_UPDATE_RESTART => {
            with_app(|app| app.command(Command::Update));
            0
        }
        WM_PROGRESS => {
            with_app(|app| {
                if matches!(app.job, Job::Typing(_)) {
                    app.tray.set_look(Look::Typing(wparam as u8));
                }
            });
            0
        }
        WM_FINISHED => {
            let outcome = Outcome::ALL.get(wparam).copied().unwrap_or(Outcome::Done);
            with_app(|app| app.finished(outcome));
            0
        }
        // From `install`, to quit before it's uninstalled or replaced. Not
        // the tray's Quit, so it doesn't install a downloaded update.
        WM_CLOSE => {
            with_app(App::quit);
            0
        }
        WM_SECOND => {
            with_app(|app| {
                let how = match app.hotkey {
                    Some(h) => format!("Press {h} where you're typing, or click the tray icon."),
                    None => "Click the tray icon to type your clipboard.".into(),
                };
                app.tray.balloon("CubeType is already running", &how, false);
            });
            0
        }
        _ => {
            let readd = with_app(|app| {
                let created = app.taskbar_created == msg;
                if created {
                    app.tray.readd();
                }
                created
            });
            if readd == Some(true) {
                return 0;
            }
            // SAFETY: forwarding unhandled messages is required.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

fn main() {
    update::run_if_asked(); // `--apply-update`: Rune's helper swapping in an update.
    // Just installed, by `install::install`; and the downloaded copy it was
    // moved from, to delete.
    let (mut installed, mut moved_from, mut updated) = (false, None, false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--settings" => {
                // A headless render (`--snap`, `--tree`) draws its own copy
                // even while the real one is open.
                if rune::is_headless() || !focus_settings() {
                    settings_ui::run();
                }
                return;
            }
            // Copies CubeType to the Programs folder and starts it from there.
            "--install" => {
                if let Err(e) = install::install() {
                    install::message("Install CubeType", &e, windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR);
                    std::process::exit(1);
                }
                return;
            }
            // What Settings > Apps runs.
            "--uninstall" => std::process::exit(install::uninstall()),
            "--installed" => installed = true,
            // Started by Rune's helper after Restart to update.
            "--updated" => updated = true,
            "--moved-from" => moved_from = args.next().map(std::path::PathBuf::from),
            _ => {}
        }
    }
    // Still the only thread.
    let ready_dir = update::take_ready_dir();
    let class = wide(CLASS_NAME);
    // SAFETY: plain Win32 calls with valid, NUL-terminated strings.
    unsafe {
        let running = FindWindowW(class.as_ptr(), null());
        if !running.is_null() {
            PostMessageW(running, WM_SECOND, 0, 0);
            return;
        }
        // A downloaded copy, run for the first time, offers to install itself.
        if !installed && install::place() == install::Place::Elsewhere && first_run() && install::offer() {
            return;
        }
        // So the tray icon is drawn for the screen's scale, not stretched.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // SAFETY: as above.
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinstance;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // A hidden top-level window rather than a message-only one, so it
        // receives the "TaskbarCreated" broadcast after Explorer restarts,
        // and FindWindowW finds it.
        CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, 0 as HWND, 0 as _, hinstance, null())
    };
    if hwnd.is_null() {
        eprintln!("couldn't create CubeType's window");
        std::process::exit(1);
    }

    let first_run = first_run();
    if let Some(old) = moved_from {
        install::remove_moved(old);
    }
    // Listed in Settings > Apps (with this version), to uninstall it there.
    let listed = install::register();
    let finished = if installed { install::finish() } else { Ok(()) };
    let (settings, error) = Settings::load();
    let tray = match Tray::new(hwnd, WM_TRAY, String::new()) {
        Ok(tray) => tray,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let mut app = App {
        hwnd,
        tray,
        settings,
        hotkey: None,
        modified: modified(),
        job: Job::Idle,
        paused: false,
        // SAFETY: a NUL-terminated string.
        taskbar_created: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
        updater: update::start(hwnd, WM_UPDATE),
    };
    app.apply_hotkey();
    for e in [listed.err(), finished.err()].into_iter().flatten() {
        app.tray.balloon("Not fully installed", &e, true);
    }
    if let Some(e) = error {
        app.tray.balloon("Settings not read", &format!("settings.toml: {e}. Using the defaults."), true);
    } else if first_run || installed {
        if first_run {
            app.save();
        }
        let how = match app.hotkey {
            Some(h) => format!("Copy some text, then press {h} where it should be typed."),
            None => "Copy some text, then click the tray icon.".into(),
        };
        if installed {
            app.tray.balloon("CubeType is installed", &format!("It's in the Start menu and starts with Windows. {how}"), false);
        } else {
            app.tray.balloon("CubeType is in the tray", &how, false);
        }
    }
    APP.with(|a| *a.borrow_mut() = Some(app));
    // SAFETY: our own window.
    unsafe { SetTimer(hwnd, WATCH_TIMER, 2000, None) };
    update::signal_ready(ready_dir);
    // Shows the settings window where updates stand from the start.
    with_app(App::poll_updates);
    if updated {
        with_app(|app| open_settings(&app.tray));
    }

    // SAFETY: the standard message loop.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0 as HWND, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Let go of the tray icon before going.
    APP.with(|a| a.borrow_mut().take());
}
