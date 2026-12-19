//! Updating the installed copy from GitHub releases, with Rune's updater
//! (`rune_update`), as keypulse does.
//!
//! Each release carries a zip of `cubetype.exe` and a `latest.json` signed
//! with the release key (`release.yml`). The installed copy's tray checks
//! `releases/latest/download/latest.json` half a minute after it starts and
//! every 6 hours, checks the signature, and downloads and verifies a newer
//! version in the background. Rune's `--apply-update` helper then swaps the
//! install folder once CubeType has exited:
//!
//! - **Restart to update**, in the settings window or the tray menu, starts
//!   the new version straight away, and puts the old one back if it doesn't
//!   start.
//! - **Quit CubeType** in the tray menu installs it too, so it runs next time.
//!
//! The updater runs in the tray, the process that's always there. The
//! settings window shows where it stands, which the tray keeps in its hidden
//! window's title (`Status::encode`), and asks it to check or restart with
//! `WM_UPDATE_CHECK` and `WM_UPDATE_RESTART`.
//!
//! Only the installed copy updates itself: Rune swaps the whole folder the
//! exe is in, which for a downloaded copy could be Downloads. Debug builds
//! don't check either.

use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::Arc;
use std::time::Duration;

use rune_update::machine::View;
use rune_update::service::{Answer, Ticket, UpdaterService};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetWindowTextW, WM_GETTEXT,
};

use crate::install::{self, Place};
use crate::settings::Settings;
use crate::wide;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Public half of the key that signs `latest.json`; the private half is the
/// `CUBETYPE_UPDATE_SIGNING_KEY` repository secret.
const PUBLIC_KEY: [u8; 32] = [
    0x48, 0xbe, 0xe1, 0x75, 0x0f, 0x2a, 0x16, 0x43, 0x78, 0x7e, 0x8b, 0x0b, 0x66, 0x45, 0x87, 0x8e, 0xb2, 0xc6, 0x1a,
    0x1f, 0x00, 0xdf, 0x87, 0xe3, 0x08, 0xf0, 0x25, 0x60, 0xe3, 0x1a, 0x3b, 0xf5,
];

/// Where updates stand, and the button beside it in the settings window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub action: Option<Action>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Check,
    Restart,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Check => "Check for updates",
            Action::Restart => "Restart to update",
        }
    }
}

impl Status {
    /// As the tray's window title carries it: a letter for the button, a
    /// tab, then the text.
    fn encode(&self) -> String {
        let letter = match self.action {
            Some(Action::Check) => 'c',
            Some(Action::Restart) => 'r',
            None => '-',
        };
        format!("{letter}\t{}", self.text)
    }

    fn decode(title: &str) -> Option<Self> {
        let (letter, text) = title.split_once('\t')?;
        let action = match letter {
            "c" => Some(Action::Check),
            "r" => Some(Action::Restart),
            "-" => None,
            _ => return None,
        };
        Some(Self { text: text.to_owned(), action })
    }

    /// What the running tray says, for the settings window. None when the
    /// tray isn't running, or isn't updating (not installed, or a debug
    /// build).
    pub fn of_tray() -> Option<Self> {
        let mut buf = [0u16; 512];
        let mut len = 0;
        // SAFETY: a NUL-terminated class name; WM_GETTEXT is given the
        // buffer's length, and is marshalled across processes by Windows.
        let sent = unsafe {
            let tray = FindWindowW(wide(crate::CLASS_NAME).as_ptr(), null());
            if tray.is_null() {
                return None;
            }
            SendMessageTimeoutW(
                tray,
                WM_GETTEXT,
                buf.len(),
                buf.as_mut_ptr() as isize,
                SMTO_ABORTIFHUNG,
                500,
                &mut len,
            )
        };
        if sent == 0 {
            return None;
        }
        Self::decode(&String::from_utf16_lossy(&buf[..len.min(buf.len())]))
    }
}

/// Runs Rune's `--apply-update` helper and exits, when this launch is one.
/// Must come first: the helper is a copy of the new exe, and starts while
/// this one still runs.
pub fn run_if_asked() {
    rune_update::windows::run_if_asked_with(|| rune_update::windows::supervisor::SupervisorConfig {
        // Rune refreshes Settings › Apps through its own installer, which
        // CubeType doesn't use; the helper is the new version, so this sets
        // that.
        on_post_publish_refresh: Some(Arc::new(|root: &Path| install::relist(root))),
        ..Default::default()
    });
}

/// After Restart to update, Rune's helper waits for the new version to say
/// it's started, by a file in the folder `RUNE_READY_DIR` names, or a window
/// it can see. The tray's window is hidden, so this takes the folder from
/// the environment, for `signal_ready` once the tray is up, along with the
/// helper's other variables, so the settings window (started from here, and
/// drawn with Rune) doesn't take them as its own. Must be called while
/// CubeType is the only thread.
pub fn take_ready_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("RUNE_READY_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    let theirs: Vec<_> = std::env::vars_os()
        .map(|(k, _)| k)
        .filter(|k| {
            let k = k.to_string_lossy();
            k == "RUNE_READY_DIR" || k.starts_with("RUNE_UPDATE")
        })
        .collect();
    for key in theirs {
        // SAFETY: no other threads yet, as the caller promises.
        unsafe { std::env::remove_var(key) };
    }
    dir
}

/// Tells Rune's helper the tray is up (see `take_ready_dir`): a file named
/// `<anything>.<pid>`, written beside and renamed in, as it skips names
/// starting with a dot.
pub fn signal_ready(dir: Option<PathBuf>) {
    let Some(dir) = dir else { return };
    let pid = std::process::id();
    let (part, done) = (dir.join(format!(".cubetype.{pid}.part")), dir.join(format!("cubetype.{pid}")));
    let receipt = format!("{{\"pid\":{pid},\"bundle_id\":\"{}\",\"ready_ms\":0,\"rune\":\"\"}}\n", APP_ID);
    if let Err(e) = std::fs::write(&part, receipt).and_then(|()| std::fs::rename(&part, &done)) {
        eprintln!("couldn't tell the updater CubeType started: {e}");
    }
}

const APP_ID: &str = "st.cubityfir.cubetype";

/// The updater, while it runs: only in the installed copy of a release build.
#[derive(Default)]
pub struct Updater {
    service: Option<UpdaterService>,
    /// The version Restart to update last failed to start, and why; shown
    /// while it stays ready.
    restart_error: Option<(String, String)>,
    /// Checks and installs asked for, until the updater answers them.
    pending: Vec<Ticket>,
    /// What the tray's title says now.
    published: Option<Status>,
}

/// Starts checking for updates, in the installed copy of a release build.
/// Wakes `hwnd` with `wake` when there's news, for `Updater::poll`.
pub fn start(hwnd: HWND, wake: u32) -> Updater {
    use rune_update::config::UpdaterConfig;
    use rune_update::feed::GitHubReleasesFeed;
    use rune_update::platform::Platform;
    use rune_update::store::FileUpdateStore;
    use rune_update::transport::UreqTransport;
    use rune_update::trust::{SignatureMode, TrustPolicy};
    use rune_update::windows::{WindowsOptions, WindowsPlatform};

    if cfg!(debug_assertions) || install::place() != Place::Home {
        return Updater::default();
    }
    let Some(data) = Settings::path().as_deref().and_then(Path::parent).map(Path::to_path_buf) else {
        return Updater::default();
    };
    // The swap replaces the install folder, so data kept in it would go.
    // Compares where both really are on disk; when that can't be told,
    // doesn't update.
    let exe = std::env::current_exe().ok();
    let _ = std::fs::create_dir_all(&data);
    let root = exe.as_deref().and_then(Path::parent).map(std::fs::canonicalize);
    let data_inside = match (std::fs::canonicalize(&data), root) {
        (Ok(data), Some(Ok(root))) => data.starts_with(&root),
        _ => true,
    };
    if data_inside {
        eprintln!("not updating, as the settings folder may be inside the install folder");
        return Updater::default();
    }
    let mut config = UpdaterConfig::new("cubetype", VERSION);
    config.bundle_id = APP_ID.to_owned();
    // Warming runs the staged `cubetype.exe --version`, which would start a
    // second tray.
    config.prewarm = false;
    config.initial_delay = Duration::from_secs(30);
    config.check_interval = Duration::from_secs(6 * 60 * 60);
    config.install_on_quit = true; // Only when the tray's Quit asks (`quitting`).
    config.trust = TrustPolicy {
        ed25519_public_keys: vec![PUBLIC_KEY],
        signature_mode: SignatureMode::Required,
        enforce_monotonic_sequence: true,
        ..TrustPolicy::default()
    };
    let store = Arc::new(FileUpdateStore::new(data.join("update.json")));
    let platform_config = config.clone();
    let platform_store = store.clone();
    let make = Box::new(move || {
        let feed = Arc::new(GitHubReleasesFeed::latest_download("CubityFirst", "cubetype"));
        let options = WindowsOptions {
            // `start` only runs in the copy CubeType installed itself
            // (`install.rs`), which Rune's own installer doesn't know of.
            force_owned: true,
            // Opens the settings again, which is where Restart to update is
            // usually pressed, showing the new version.
            relaunch_args: Some(vec!["--updated".into()]),
            ..WindowsOptions::default()
        };
        let platform = WindowsPlatform::build(
            &exe?,
            platform_config,
            feed,
            Arc::new(UreqTransport::new()),
            Some(platform_store),
            None,
            options,
        )?;
        Some(platform as Arc<dyn Platform>)
    });
    // HWNDs aren't Send; it's only posted to.
    let hwnd = hwnd as isize;
    // SAFETY: posting to the tray's window, which outlives the updater.
    let waker: rune::Waker = Arc::new(move || unsafe {
        PostMessageW(hwnd as HWND, wake, 0, 0);
    });
    let service = UpdaterService::start(&config, make, Some(store), None, None, Some(waker));
    Updater { service: Some(service), ..Updater::default() }
}

impl Updater {
    /// Picks up what the updater thread did. A restart that was asked for
    /// goes ahead; returns true once Rune's helper has started, when CubeType
    /// must quit for it.
    pub fn poll(&mut self) -> bool {
        let Some(service) = &mut self.service else { return false };
        service.poll();
        if let Some(attempt) = service.pending_quit_consent() {
            service.approve_quit(attempt);
        }
        let mut waiting = Vec::new();
        for ticket in self.pending.drain(..) {
            match service.take_answer(ticket) {
                Some(Answer::Installed(Err(err))) => {
                    // A failed restart goes back to Ready for the version it
                    // tried, which may be newer than the one shown when
                    // Restart was pressed.
                    if let View::Ready(version) = &service.snapshot().state {
                        self.restart_error = Some((version.clone(), err));
                    }
                }
                Some(_) => {} // A failed check shows as the updater's own error.
                None => waiting.push(ticket),
            }
        }
        self.pending = waiting;
        service.take_handoff_quit()
    }

    /// Checks now.
    pub fn check(&mut self) {
        let Some(service) = &mut self.service else { return };
        self.restart_error = None;
        let ticket = service.check();
        self.pending.push(ticket);
    }

    /// Asks to quit into the downloaded update; `poll` says when to.
    pub fn restart(&mut self) {
        let Some(service) = &mut self.service else { return };
        self.restart_error = None;
        let ticket = service.install();
        self.pending.push(ticket);
    }

    /// From the tray's Quit: hands a downloaded update to Rune's helper,
    /// which installs it once CubeType has exited. Waits for the helper to
    /// start, or quitting would end it too. Returns whether it's installing
    /// one. Other quits (installing or uninstalling, Windows shutting down)
    /// don't come here, so they install nothing.
    pub fn quitting(&mut self) -> bool {
        let Some(service) = &mut self.service else { return false };
        let installing = service.quitting();
        service.finish_quit();
        installing
    }

    /// The version that's downloaded and ready to restart into.
    pub fn ready(&self) -> Option<String> {
        match &self.service.as_ref()?.snapshot().state {
            View::Ready(version) => Some(version.clone()),
            _ => None,
        }
    }

    pub fn status(&self) -> Option<Status> {
        let service = self.service.as_ref()?;
        let snapshot = service.snapshot();
        let (text, action) = match &snapshot.state {
            View::Starting | View::Idle => (format!("CubeType {VERSION}"), Some(Action::Check)),
            View::Disabled => (format!("CubeType {VERSION} \u{b7} updates are off"), None),
            View::Checking => ("Checking for updates\u{2026}".to_owned(), None),
            View::Downloading(version) => {
                let percent = snapshot
                    .progress
                    .and_then(|p| p.fraction())
                    .map(|f| format!(" {:.0}%", f * 100.0))
                    .unwrap_or_default();
                (format!("Downloading CubeType {version}\u{2026}{percent}"), None)
            }
            View::UpToDate => (format!("CubeType {VERSION} is up to date"), Some(Action::Check)),
            View::Ready(version) => match &self.restart_error {
                Some((failed, err)) if failed == version => {
                    (format!("Couldn't restart into CubeType {version}: {err}"), Some(Action::Restart))
                }
                _ => (
                    format!("CubeType {version} is ready \u{b7} installs when you quit from the tray"),
                    Some(Action::Restart),
                ),
            },
            View::Installing(version) => (format!("Installing CubeType {version}\u{2026}"), None),
            View::Installed(version) => {
                (format!("CubeType {version} is installed \u{b7} quit CubeType to start it"), None)
            }
            View::DownloadRequired(version) => {
                (format!("CubeType {version} is out \u{b7} get it from GitHub releases"), Some(Action::Check))
            }
            View::Error(err) => (format!("Couldn't update: {err}"), Some(Action::Check)),
        };
        Some(Status { text, action })
    }

    /// Puts the status in the tray's window title, for the settings window,
    /// when it's changed.
    pub fn publish(&mut self, hwnd: HWND) {
        let status = self.status();
        if status == self.published {
            return;
        }
        let title = status.as_ref().map_or_else(|| crate::CLASS_NAME.to_owned(), Status::encode);
        // SAFETY: our own window and a NUL-terminated string.
        unsafe { SetWindowTextW(hwnd, wide(&title).as_ptr()) };
        self.published = status;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_survives_the_title() {
        for action in [None, Some(Action::Check), Some(Action::Restart)] {
            let status = Status { text: "CubeType 1.2.3 is ready \u{b7} tabs\tand all".into(), action };
            assert_eq!(Status::decode(&status.encode()), Some(status));
        }
        // The title the tray starts with, before the updater says anything.
        assert_eq!(Status::decode(crate::CLASS_NAME), None);
    }
}
