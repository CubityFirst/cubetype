//! The settings window, opened from the tray as `cubetype --settings`: its
//! own process, so the tray stays small while it isn't open. It saves as
//! you change things, once they're valid, and tells the tray to read them
//! again.
//!
//! Drawn with Rune in keypulse's look: a monochrome palette that follows the
//! system's light or dark mode, and a titlebar the window draws itself, in
//! its own colour, with Windows' caption buttons over its trailing edge.
//! Each setting is a row: its name and what it does, with its control on
//! the right.

use rune::{
    App, AppSpec, Color, Cx, Drag, El, Key, KeyEvent, TextEdit, TextStyle, Titlebar, Tx, col, el,
    oklch, oklcha, row, text, text_input,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

use crate::hotkey::Hotkey;
use crate::install::{self, Place};
use crate::settings::{Settings, Speed};
use crate::update::{self, Action, Status};
use crate::{autostart, wide};

/// The window's title, which the tray finds it by.
pub const TITLE: &str = "CubeType settings";

const SIZE: (f32, f32) = (540.0, 448.0);
/// The band at the top the app draws as the titlebar: it drags the window,
/// and Windows' caption buttons sit over its trailing edge.
const TITLEBAR_H: f32 = 36.0;

const SMALL: TextStyle = TextStyle::new(11.0, 500.0);
const BODY: TextStyle = TextStyle::new(12.5, 400.0);
const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
const BRAND: TextStyle = TextStyle::new(12.0, 650.0);

/// The countdown slider's range, in seconds, and its width.
const COUNTDOWN: (u8, u8) = (1, 10);
const SLIDER_W: f32 = 140.0;
const THUMB: f32 = 14.0;

pub fn run() {
    // The icon `build.rs` puts in the .exe, for the title bar and taskbar.
    rune::set_app_icon_resource(1);
    let live = !rune::is_headless();
    let app = App::new(AppSpec::<State> {
        scenes: &[
            ("recording", scene_recording),
            ("hotkey-taken", scene_hotkey_taken),
            ("not-installed", scene_not_installed),
            ("update-ready", scene_update_ready),
        ],
        min_size: Some(SIZE),
        ..AppSpec::without_init(TITLE, SIZE, view)
    })
    .titlebar(Titlebar::new(TITLEBAR_H))
    .centered()
    .on_key_capture(record)
    // Gives the hotkey back to the tray if the window closes, or loses
    // focus, while recording one, and saves what changed meanwhile.
    .on_close(|s: &mut State, _| {
        if s.recording {
            s.stop_recording();
        }
    })
    .on_focus(|s: &mut State, focused, _| {
        if !focused && s.recording {
            s.stop_recording();
        }
    });
    if live {
        watch_updates(app.handle());
    }
    app.init(move || State::new(live)).run();
}

/// Keeps the window's update status as the tray's updater has it
/// (`update.rs`), checking twice a second while the window's open.
fn watch_updates(handle: rune::AppHandle<State>) {
    std::thread::spawn(move || {
        let mut last = None;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let now = Status::of_tray();
            if now != last {
                last.clone_from(&now);
                handle.update(move |s: &mut State, _: &mut Tx| s.update = now);
            }
        }
    });
}

pub struct State {
    draft: Settings,
    saved: Settings,
    hotkey: TextEdit,
    autostart: bool,
    /// Whether this copy runs from the install folder.
    installed: bool,
    /// Waiting for a key combination to fill the hotkey in with.
    recording: bool,
    /// Why the hotkey can't be used, if it can't.
    hotkey_problem: Option<String>,
    /// Why the settings couldn't be read or saved.
    error: Option<String>,
    /// Where updates stand, from the tray; None when it isn't updating.
    update: Option<Status>,
    /// False in a headless render, which mustn't save or touch the tray.
    live: bool,
}

impl State {
    fn new(live: bool) -> Self {
        let (settings, error) = Settings::load();
        let mut s = Self {
            hotkey: TextEdit::new(settings.hotkey.as_str()),
            draft: settings.clone(),
            saved: settings,
            autostart: autostart::enabled(),
            installed: install::place() == Place::Home,
            recording: false,
            hotkey_problem: None,
            error: error.map(|e| format!("settings.toml couldn't be read ({e}), so these are the defaults.")),
            update: if live { Status::of_tray() } else { None },
            live,
        };
        s.check_hotkey();
        s
    }

    fn set_recording(&mut self, on: bool) {
        if self.recording != on {
            self.recording = on;
            // The tray lets go of its hotkey meanwhile, so pressing it comes
            // here rather than typing the clipboard.
            if self.live {
                tell_tray(crate::WM_PAUSE_HOTKEY, usize::from(on));
            }
        }
    }

    fn stop_recording(&mut self) {
        self.set_recording(false);
        self.changed();
    }

    /// Copies the hotkey field into the draft when it's been edited.
    fn sync_hotkey(&mut self) {
        if self.hotkey.text != self.draft.hotkey {
            self.draft.hotkey = self.hotkey.text.clone();
            self.changed();
        }
    }

    /// After any change: checks the hotkey and saves if it can.
    fn changed(&mut self) {
        self.check_hotkey();
        self.autosave();
    }

    /// Checks the hotkey: that it's one, and that another app hasn't taken it
    /// (the tray's own is left alone).
    fn check_hotkey(&mut self) {
        self.hotkey_problem = match Hotkey::parse(&self.draft.hotkey) {
            Err(e) => Some(e),
            Ok(h) if Hotkey::parse(&self.saved.hotkey).ok() == Some(h) => None,
            Ok(h) if !h.available() => Some(format!("{h} is taken by another app.")),
            Ok(_) => None,
        };
    }

    /// Saves the draft if it's changed and can be used.
    fn autosave(&mut self) {
        if self.hotkey_problem.is_some() || self.recording || !self.live {
            return;
        }
        let Ok(h) = Hotkey::parse(&self.draft.hotkey) else { return };
        let settings = Settings { hotkey: h.to_string(), ..self.draft.clone() };
        if settings == self.saved {
            return;
        }
        match settings.save() {
            Ok(()) => {
                self.saved = settings;
                self.error = None;
                tell_tray(crate::WM_RELOAD, 0);
            }
            Err(e) => self.error = Some(format!("Couldn't save the settings: {e}")),
        }
    }

    fn set_countdown(&mut self, n: i32) {
        let n = n.clamp(i32::from(COUNTDOWN.0), i32::from(COUNTDOWN.1)) as u8;
        if n != self.draft.countdown {
            self.draft.countdown = n;
            self.changed();
        }
    }
}

/// Takes the key presses while recording, before anything else sees them,
/// and fills the hotkey in with the first combination.
fn record(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.recording {
        return false;
    }
    let m = e.mods;
    if e.key == Key::Escape && !(m.ctrl || m.alt || m.shift || m.logo) {
        s.stop_recording();
        return true;
    }
    let Some(vk) = virtual_key(&e.key, tx.key_base()) else { return true };
    let mut mods = 0;
    for (on, flag) in [(m.ctrl, MOD_CONTROL), (m.alt, MOD_ALT), (m.shift, MOD_SHIFT), (m.logo, MOD_WIN)] {
        if on {
            mods |= flag;
        }
    }
    // Through its name and back, to check it's one a hotkey can be.
    let Ok(h) = Hotkey::parse(&Hotkey { mods, vk }.to_string()) else { return true };
    s.draft.hotkey = h.to_string();
    s.hotkey = TextEdit::new(s.draft.hotkey.as_str());
    s.stop_recording();
    true
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let m = Mono::new(cx.system_dark());
    cx.caption_color(m.text);
    let titlebar = row()
        .key("titlebar")
        .w_full()
        .h(TITLEBAR_H)
        .px(28.0)
        .items_center()
        .window_drag()
        .child(text("CubeType").key("brand").font(BRAND).color(m.dim));
    let mut general = section("general", "GENERAL", &m).child(autostart_row(s, &m)).child(install_row(s, &m));
    if s.installed {
        general = general.child(update_row(s, &m));
    }
    let typing = section("typing", "TYPING", &m)
        .child(setting("hotkey", "Hotkey", Some("Types the clipboard where you're typing."), hotkey_editor(s, &m), &m))
        .child(setting(
            "speed",
            "Speed",
            Some("Slow suits remote desktops and virtual machines that drop keys."),
            speed_picker(s, &m),
            &m,
        ))
        .child(setting(
            "countdown",
            "Countdown",
            Some("How long a click on the tray icon waits for you to click where the text goes."),
            countdown_slider(s, &m),
            &m,
        ));
    let mut content = col()
        .key("content")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(28.0)
        .pt(4.0)
        .pb(22.0)
        .child(col().w_full().gap(24.0).child(general).child(typing));
    // A problem, when there is one, at the bottom.
    if let Some(message) = message_row(s, &m) {
        content = content.child(el().grow(1.0).min_h(12.0)).child(message);
    }
    col().key("root").w_full().h_full().fill(m.bg).child(titlebar).child(content)
}

/// A heading over a group of settings.
fn section(key: &'static str, heading: &'static str, m: &Mono) -> El {
    col().key(key).w_full().gap(12.0).child(text(heading).font(SMALL).color(m.dim))
}

/// One setting: its name, what it does, and its control on the right.
fn setting(key: &'static str, title: &'static str, detail: Option<&str>, control: El, m: &Mono) -> El {
    let mut words = col().gap(3.0).grow(1.0).shrink().min_w(0.0).child(text(title).font(LABEL).color(m.text));
    if let Some(detail) = detail {
        words = words.child(text(detail.to_owned()).w_full().wrap().font(SMALL).color(m.dim));
    }
    row().key(key).w_full().min_h(32.0).gap(24.0).items_center().child(words).child(control)
}

fn autostart_row(s: &State, m: &Mono) -> El {
    let switch = switch("autostart/switch", "Start with Windows", s.autostart, m, |s: &mut State| {
        if !s.live {
            return;
        }
        let on = !s.autostart;
        match autostart::set(on) {
            Ok(()) => s.autostart = on,
            Err(e) => s.error = Some(e),
        }
    });
    setting("autostart", "Start with Windows", Some("Runs CubeType in the tray when you sign in."), switch, m)
}

/// Whether CubeType's installed, and a button to install it if not.
fn install_row(s: &State, m: &Mono) -> El {
    if s.installed {
        return setting("install", "Installed", Some("Uninstall it from Windows Settings \u{203a} Apps."), el(), m);
    }
    let button = button("install/button", "Install", m, |s: &mut State, tx: &mut Tx| {
        if !s.live {
            return;
        }
        match install::install() {
            // The installed copy takes over the tray and says so.
            Ok(()) => tx.close_window(),
            Err(e) => s.error = Some(e),
        }
    });
    setting(
        "install",
        "Install CubeType",
        Some("Copies it to your Programs folder, adds it to the Start menu, starts it with Windows and keeps it up to date."),
        button,
        m,
    )
}

/// Where updates stand, with Check for updates or Restart to update, as
/// keypulse has it. The tray does the updating; this asks it to.
fn update_row(s: &State, m: &Mono) -> El {
    let fallback = Status { text: format!("CubeType {}", update::VERSION), action: None };
    let status = s.update.as_ref().unwrap_or(&fallback);
    let control = match status.action {
        Some(action) => button("update/button", action.label(), m, move |s: &mut State| {
            if !s.live {
                return;
            }
            let (msg, now) = match action {
                Action::Check => (crate::WM_UPDATE_CHECK, "Checking for updates\u{2026}"),
                Action::Restart => (crate::WM_UPDATE_RESTART, "Restarting\u{2026}"),
            };
            tell_tray(msg, 0);
            // Until the tray says otherwise.
            s.update = Some(Status { text: now.to_owned(), action: None });
        }),
        None => el(),
    };
    setting("update", "Updates", Some(&status.text), control, m)
}

fn hotkey_editor(s: &State, m: &Mono) -> El {
    if s.recording {
        return row()
            .gap(8.0)
            .items_center()
            .child(
                row()
                    .key("hotkey/recording")
                    .role("status")
                    .label("Press a key combination")
                    .w(150.0)
                    .h(32.0)
                    .px(10.0)
                    .items_center()
                    .radius(8.0)
                    .fill(m.key)
                    .border(1.0, m.glow_edge)
                    .child(text("Press a key\u{2026}").font(BODY).color(m.text)),
            )
            .child(button("hotkey/cancel", "Cancel", m, |s: &mut State| s.stop_recording()));
    }
    let input = text_input(&s.hotkey, BODY)
        .single_line()
        .align_y(rune::Align::Center)
        .key("hotkey/input")
        .label("Hotkey")
        .placeholder(crate::settings::DEFAULT_HOTKEY, m.label)
        .color(m.text)
        .w(150.0)
        .h(32.0)
        .px(10.0)
        .radius(8.0)
        .fill(m.key)
        .border(1.0, if s.hotkey_problem.is_some() { m.glow_edge } else { m.edge })
        .on_edit(hotkey_edit)
        // Picks up what was typed, in time for this frame.
        .on_input_change(|s: &mut State, _| s.sync_hotkey());
    row().gap(8.0).items_center().child(input).child(button("hotkey/record", "Record", m, |s: &mut State, tx: &mut Tx| {
        s.set_recording(true);
        // Out of the text field, so the keys come to `record`.
        tx.blur();
    }))
}

fn hotkey_edit(s: &mut State) -> &mut TextEdit {
    &mut s.hotkey
}

/// Slow, Normal or Fast, as keypulse's range picker: a strip of tabs.
fn speed_picker(s: &State, m: &Mono) -> El {
    let mut strip = row().key("speed/picker").role("tablist").label("Speed").gap(2.0).items_center();
    for speed in Speed::ALL {
        let key = match speed {
            Speed::Slow => "speed/slow",
            Speed::Normal => "speed/normal",
            Speed::Fast => "speed/fast",
        };
        strip = strip.child(tab(key, speed.label(), s.draft.speed == speed, m, move |s: &mut State| {
            if s.draft.speed != speed {
                s.draft.speed = speed;
                s.changed();
            }
        }));
    }
    strip
}

/// The countdown, 1 to 10 seconds: a thin track like keypulse's push
/// progress bar, with a knob to drag, and arrow keys while it's focused.
fn countdown_slider(s: &State, m: &Mono) -> El {
    let (lo, hi) = COUNTDOWN;
    let n = s.draft.countdown.clamp(lo, hi);
    let frac = f32::from(n - lo) / f32::from(hi - lo);
    let travel = SLIDER_W - THUMB;
    let track_y = (20.0 - 3.0) / 2.0;
    let slider = el()
        .key("countdown/slider")
        .role("slider")
        .label("Countdown")
        .range_value(f64::from(n), f64::from(lo), f64::from(hi))
        .focusable(true)
        .size(SLIDER_W, 20.0)
        .on_drag(move |s: &mut State, d: &mut Drag, _: &mut Tx| {
            let at = ((d.x - THUMB / 2.0) / travel).clamp(0.0, 1.0);
            s.set_countdown(i32::from(lo) + (at * f32::from(hi - lo)).round() as i32);
        })
        .on_step(|s: &mut State, delta, _| {
            let n = i32::from(s.draft.countdown) + delta;
            s.set_countdown(n);
        })
        .on_step_limit(|s: &mut State, end, _| s.set_countdown(if end { i32::from(COUNTDOWN.1) } else { i32::from(COUNTDOWN.0) }))
        .child(el().absolute(THUMB / 2.0, track_y).size(travel, 3.0).radius(1.5).fill(m.track))
        .child(el().absolute(THUMB / 2.0, track_y).size(travel * frac, 3.0).radius(1.5).fill(m.text))
        .child(el().key("countdown/thumb").absolute(travel * frac, 3.0).size(THUMB, THUMB).radius(THUMB / 2.0).fill(m.text).border(2.0, m.bg));
    row()
        .gap(12.0)
        .items_center()
        .child(slider)
        .child(el().w(30.0).child(text(format!("{n} s")).key("countdown/value").font(LABEL).color(m.text)))
}

/// Why the hotkey can't be used, or the settings couldn't be read or saved.
fn message_row(s: &State, m: &Mono) -> Option<El> {
    let message = s.error.as_ref().or(s.hotkey_problem.as_ref())?;
    Some(row().key("message").items_center().min_h(20.0).child(text(message.clone()).key("message/text").w_full().wrap().font(BODY).color(m.text)))
}

// Keypulse's controls.

/// The monochrome palette, as keypulse's.
#[derive(Clone, Copy)]
struct Mono {
    bg: Color,
    key: Color,
    key_hover: Color,
    edge: Color,
    label: Color,
    text: Color,
    dim: Color,
    track: Color,
    glow_edge: Color,
}

impl Mono {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: oklch(0.145, 0.0, 0.0),
                key: oklch(0.19, 0.0, 0.0),
                key_hover: oklch(0.22, 0.0, 0.0),
                edge: oklcha(1.0, 0.0, 0.0, 0.07),
                label: oklch(0.52, 0.0, 0.0),
                text: oklch(0.94, 0.0, 0.0),
                dim: oklch(0.58, 0.0, 0.0),
                track: oklcha(1.0, 0.0, 0.0, 0.08),
                glow_edge: oklcha(1.0, 0.0, 0.0, 0.70),
            }
        } else {
            Self {
                bg: oklch(0.975, 0.0, 0.0),
                key: oklch(1.0, 0.0, 0.0),
                key_hover: oklch(0.96, 0.0, 0.0),
                edge: oklcha(0.0, 0.0, 0.0, 0.11),
                label: oklch(0.55, 0.0, 0.0),
                text: oklch(0.18, 0.0, 0.0),
                dim: oklch(0.5, 0.0, 0.0),
                track: oklcha(0.0, 0.0, 0.0, 0.08),
                glow_edge: oklcha(0.0, 0.0, 0.0, 0.65),
            }
        }
    }
}

fn button<M>(key: &'static str, label: &'static str, m: &Mono, on_press: impl rune::IntoPressHandler<M>) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(32.0)
        .px(14.0)
        .center()
        .radius(8.0)
        .fill(m.key)
        .border(1.0, m.edge)
        .hover_fill(m.key_hover)
        .on_press(on_press)
        .child(text(label).font(LABEL).color(m.text))
}

/// One tab in a tab strip; `on` is the selected one.
fn tab<M>(key: &'static str, label: &'static str, on: bool, m: &Mono, on_press: impl rune::IntoPressHandler<M>) -> El {
    let tab = row()
        .key(key)
        .role("tab")
        .label(label)
        .checked(on)
        .focusable(true)
        .h(26.0)
        .px(10.0)
        .center()
        .radius(6.0)
        .border(1.0, if on { m.edge } else { Color::TRANSPARENT })
        .hover_fill(m.key_hover)
        .on_press(on_press)
        .child(text(label).font(LABEL).color(if on { m.text } else { m.dim }));
    if on { tab.fill(m.key) } else { tab }
}

/// An on/off switch.
fn switch(key: &'static str, label: &'static str, on: bool, m: &Mono, on_press: impl Fn(&mut State) + 'static) -> El {
    el()
        .key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .size(36.0, 20.0)
        .radius(10.0)
        .fill(if on { m.text } else { m.track })
        .border(1.0, m.edge)
        .on_press(on_press)
        .child(el().absolute(if on { 18.0 } else { 3.0 }, 3.0).size(14.0, 14.0).radius(7.0).fill(if on { m.bg } else { m.dim }))
}

/// The virtual-key code of a key Rune reports. Characters go by the key's
/// unshifted character (`base`), as `Shift + 1` arrives as "!"; failing
/// that, by the key that's down, since hotkeys are by key, not character.
fn virtual_key(key: &Key, base: Option<char>) -> Option<u16> {
    let named = match key {
        Key::Escape | Key::Modifier { .. } => return None,
        Key::Enter => Some(0x0d),
        Key::Tab => Some(0x09),
        Key::Insert => Some(0x2d),
        Key::Delete => Some(0x2e),
        Key::Home => Some(0x24),
        Key::End => Some(0x23),
        Key::PageUp => Some(0x21),
        Key::PageDown => Some(0x22),
        Key::Pause => Some(0x13),
        Key::ScrollLock => Some(0x91),
        Key::Function(n @ 1..=24) => Some(0x6f + u16::from(*n)),
        Key::Text(t) => character(base.or_else(|| single(t))),
        Key::Command(c) => character(base.or(Some(*c))),
        _ => None,
    };
    named.or_else(|| {
        // Any key but the mouse buttons and the modifiers.
        (0x08..0xff).find(|vk| {
            !matches!(vk, 0x10..=0x12 | 0x1b | 0x5b | 0x5c | 0xa0..=0xa5)
                // SAFETY: a plain query.
                && unsafe { GetAsyncKeyState(i32::from(*vk)) } as u16 & 0x8000 != 0
        })
    })
}

fn single(t: &str) -> Option<char> {
    let mut chars = t.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// The key for a letter, digit or space.
fn character(c: Option<char>) -> Option<u16> {
    match c? {
        ' ' => Some(0x20),
        c if c.is_ascii_alphanumeric() => Some(u16::from(c.to_ascii_uppercase() as u8)),
        _ => None,
    }
}

/// Posts `msg` to the tray, if it's running.
fn tell_tray(msg: u32, wparam: usize) {
    // SAFETY: FindWindowW/PostMessageW with a valid class name.
    unsafe {
        let hwnd = FindWindowW(wide(crate::CLASS_NAME).as_ptr(), std::ptr::null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, msg, wparam, 0);
        }
    }
}

// Scenes for headless renders (`cubetype --settings --snap out.png --scene recording`).

fn scene_recording(s: &mut State) {
    s.recording = true;
}

fn scene_hotkey_taken(s: &mut State) {
    s.hotkey = TextEdit::new("Ctrl + Alt + Delete");
    s.draft.hotkey = s.hotkey.text.clone();
    s.hotkey_problem = Some("Ctrl + Alt + Delete is taken by another app.".into());
}

fn scene_not_installed(s: &mut State) {
    s.installed = false;
}

fn scene_update_ready(s: &mut State) {
    s.installed = true;
    s.update = Some(Status {
        text: "CubeType 0.2.0 is ready \u{b7} installs when you quit from the tray".into(),
        action: Some(Action::Restart),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keys() {
        assert_eq!(virtual_key(&Key::Text("v".into()), Some('v')), Some(u16::from(b'V')));
        // Shift + 7 types "&", but it's the 7 key.
        assert_eq!(virtual_key(&Key::Text("&".into()), Some('7')), Some(u16::from(b'7')));
        assert_eq!(virtual_key(&Key::Function(12), None), Some(0x7b));
        assert_eq!(virtual_key(&Key::PageUp, None), Some(0x21));
        assert_eq!(virtual_key(&Key::Escape, None), None);
    }
}
