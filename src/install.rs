//! CubeType's place on Windows, without an installer (as snapr does it): it
//! copies itself to the current user's Programs folder (no administrator
//! rights needed), adds itself to the Start menu, starts with Windows, lists
//! itself in Settings > Apps, and uninstalls itself from there
//! (`cubetype --uninstall`).

use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, IDOK, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION,
    MB_ICONQUESTION, MB_OK, MB_OKCANCEL, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW, PostMessageW, WM_CLOSE,
};

use crate::settings::Settings;
use crate::{autostart, settings_ui, shortcut, wide};

/// Settings > Apps' entry for CubeType.
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CubeType";
/// Longest to wait for a running CubeType to quit.
const QUIT_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the Programs folder.
    Home,
    /// Wherever it was downloaded.
    Elsewhere,
    /// Built from source, in a Cargo `target` folder: it's copied rather than
    /// moved when installed, and a copy there isn't listed in Settings > Apps.
    Development,
}

fn exe() -> Result<&'static Path, String> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| std::env::current_exe().ok())
        .as_deref()
        .ok_or_else(|| "couldn't find CubeType's own file".into())
}

/// Where CubeType's own file is, worked out once.
pub fn place() -> Place {
    static PLACE: OnceLock<Place> = OnceLock::new();
    *PLACE.get_or_init(|| {
        let Ok(exe) = exe() else { return Place::Development };
        let built = exe.ancestors().any(|dir| {
            dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("target"))
                && dir.parent().is_some_and(|p| p.join("Cargo.toml").is_file())
        });
        if home().is_some_and(|home| same(exe, &home.join("cubetype.exe"))) {
            Place::Home
        } else if built || cfg!(debug_assertions) {
            Place::Development
        } else {
            Place::Elsewhere
        }
    })
}

/// `%LOCALAPPDATA%\Programs\CubeType`.
pub fn home() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("CubeType"))
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// Installs CubeType: quits one that's running, copies this file to the
/// Programs folder (over an older copy there), and starts that copy with
/// `--installed`, which does the rest. A downloaded copy is moved rather than
/// copied: the new one deletes it once it has quit.
pub fn install() -> Result<(), String> {
    let exe = exe()?;
    let home = home().ok_or("couldn't find your Programs folder")?;
    let installed = home.join("cubetype.exe");
    if !same(exe, &installed) {
        if !quit_running() {
            return Err("CubeType is still running. Quit it from its tray icon, then try again.".into());
        }
        copy(exe, &home, &installed)?;
    }
    let mut command = std::process::Command::new(&installed);
    command.arg("--installed");
    if place() == Place::Elsewhere {
        command.arg("--moved-from").arg(exe);
    }
    command.spawn().map_err(|e| format!("couldn't start {}: {e}", installed.display()))?;
    Ok(())
}

fn copy(exe: &Path, home: &Path, installed: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("couldn't copy CubeType to {}: {e}", home.display());
    std::fs::create_dir_all(home).map_err(fail)?;
    // Copied beside it first, so one that fails part-way never replaces one
    // that's there.
    let new = home.join("cubetype.exe.new");
    std::fs::copy(exe, &new).map_err(fail)?;
    // The copy that was running may take a moment to let go of its file.
    let start = Instant::now();
    loop {
        match std::fs::rename(&new, installed) {
            Ok(()) => return Ok(()),
            Err(_) if start.elapsed() < Duration::from_secs(3) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                let _ = std::fs::remove_file(&new);
                return Err(fail(e));
            }
        }
    }
}

/// What an installed copy does when `install` starts it: adds itself to the
/// Start menu and to startup.
pub fn finish() -> Result<(), String> {
    let results = [shortcut::set(true), autostart::set(true)];
    let errors: Vec<String> = results.into_iter().filter_map(Result::err).collect();
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

/// Deletes the downloaded copy CubeType was moved from, once it's quit.
pub fn remove_moved(old: PathBuf) {
    let ours = exe().is_ok_and(|exe| same(exe, &old));
    if ours || !old.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return;
    }
    std::thread::spawn(move || {
        let start = Instant::now();
        while std::fs::remove_file(&old).is_err() && old.exists() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(200));
        }
    });
}

/// Lists CubeType in Settings > Apps, so it can be uninstalled from there.
/// Only the installed copy is listed.
pub fn register() -> Result<(), String> {
    if place() != Place::Home {
        return Ok(());
    }
    let exe = exe()?;
    let dir = exe.parent().unwrap_or(exe);
    let size_kb = std::fs::metadata(exe).map_or(0, |m| (m.len() / 1024) as u32);
    let text = [
        ("DisplayName", "CubeType".to_string()),
        ("DisplayVersion", env!("CARGO_PKG_VERSION").to_string()),
        ("Publisher", "Michael Burr".to_string()),
        ("DisplayIcon", exe.display().to_string()),
        ("InstallLocation", dir.display().to_string()),
        ("UninstallString", format!("\"{}\" --uninstall", exe.display())),
        ("URLInfoAbout", env!("CARGO_PKG_REPOSITORY").to_string()),
    ];
    let numbers = [("NoModify", 1u32), ("NoRepair", 1), ("EstimatedSize", size_kb)];
    list(&text, &numbers)
}

/// Sets values in CubeType's Settings > Apps entry, making it if needed.
fn list(text: &[(&str, String)], numbers: &[(&str, u32)]) -> Result<(), String> {
    let key = wide(UNINSTALL);
    let set = |name: &str, kind, data: *const u16, bytes: usize| {
        let name = wide(name);
        // SAFETY: the strings are NUL-terminated and, like the data, outlive
        // the call; `bytes` is the data's length. The key is made if needed.
        let err = unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), kind, data.cast(), bytes as u32)
        };
        if err == ERROR_SUCCESS { Ok(()) } else { Err(format!("couldn't list CubeType in Settings > Apps (error {err})")) }
    };
    for (name, value) in text {
        let value = wide(value);
        set(name, REG_SZ, value.as_ptr(), value.len() * 2)?;
    }
    for (name, value) in numbers {
        set(name, REG_DWORD, (&raw const *value).cast(), 4)?;
    }
    Ok(())
}

/// After an update is swapped into `root`: puts this version, the new one
/// (Rune's helper is a copy of it), in Settings > Apps, as an update that
/// installs when CubeType quits isn't started to do it itself. Returns
/// whether `root` is the install folder, which is the only one listed.
pub fn relist(root: &Path) -> Result<bool, String> {
    if !home().is_some_and(|home| same(root, &home)) {
        return Ok(false);
    }
    let size_kb = std::fs::metadata(root.join("cubetype.exe")).map_or(0, |m| (m.len() / 1024) as u32);
    list(&[("DisplayVersion", env!("CARGO_PKG_VERSION").to_string())], &[("EstimatedSize", size_kb)])?;
    Ok(true)
}

/// Takes CubeType out of Settings > Apps.
fn unregister() {
    let key = wide(UNINSTALL);
    // SAFETY: the string is NUL-terminated and outlives the call.
    let err = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
    if err != ERROR_SUCCESS && err != ERROR_FILE_NOT_FOUND {
        eprintln!("couldn't take CubeType out of Settings > Apps (error {err})");
    }
}

pub fn message(title: &str, text: &str, style: MESSAGEBOX_STYLE) -> i32 {
    let (text, title) = (wide(text), wide(title));
    // SAFETY: the strings are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), style) }
}

/// Asks to install a downloaded copy the first time it's run. Returns
/// whether it was, in which case this copy should quit.
pub fn offer() -> bool {
    let yes = message(
        "Install CubeType",
        "Install CubeType?\n\nIt's moved to your Programs folder, added to the Start menu and starts with \
         Windows, so the hotkey is always there. You can turn starting with Windows off in its settings.",
        MB_YESNO | MB_ICONQUESTION,
    ) == IDYES;
    if !yes {
        return false;
    }
    match install() {
        Ok(()) => true,
        Err(e) => {
            message("Install CubeType", &format!("CubeType couldn't be installed: {e}"), MB_OK | MB_ICONERROR);
            false
        }
    }
}

/// `cubetype --uninstall`, which Settings > Apps runs: asks first, quits a
/// running CubeType, takes it out of the Start menu, startup and Settings >
/// Apps, deletes its settings if asked to, then its own file. Returns the
/// exit code.
pub fn uninstall() -> i32 {
    const TITLE: &str = "Uninstall CubeType";
    let ok = message(
        TITLE,
        "Uninstall CubeType?\n\nIt's taken out of the Start menu and stops starting with Windows.",
        MB_OKCANCEL | MB_ICONQUESTION,
    );
    if ok != IDOK {
        return 1;
    }
    let wipe = message(
        TITLE,
        "Also delete CubeType's settings?\n\nKeep them to pick up where you left off if you install it again.",
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
    ) == IDYES;
    if !quit_running() {
        message(TITLE, "CubeType is still running. Quit it from its tray icon, then try again.", MB_OK | MB_ICONERROR);
        return 1;
    }
    for result in [autostart::set(false), shortcut::set(false)] {
        if let Err(e) = result {
            eprintln!("{e}");
        }
    }
    unregister();
    if let Some(entries) = home().as_deref().and_then(Path::parent).and_then(|p| std::fs::read_dir(p).ok()) {
        for entry in entries.flatten() {
            if updater_leftover(&entry.file_name().to_string_lossy()) {
                let path = entry.path();
                let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
            }
        }
    }
    if wipe && let Some(dir) = Settings::path().as_deref().and_then(Path::parent) {
        let _ = std::fs::remove_dir_all(dir);
    }
    let deleter = exe().ok().filter(|_| place() != Place::Development).map(|exe| (exe, deleter(exe)));
    match deleter {
        Some((_, Some(mut deleter))) => {
            // Said before the file goes: it can't while this message is up.
            message(TITLE, "CubeType has been uninstalled.", MB_OK | MB_ICONINFORMATION);
            if let Err(e) = deleter.spawn() {
                eprintln!("couldn't delete CubeType's file: {e}");
            }
        }
        Some((exe, None)) => {
            let done = format!("CubeType has been uninstalled. You can delete {} now.", exe.display());
            message(TITLE, &done, MB_OK | MB_ICONINFORMATION);
        }
        None => {
            message(TITLE, "CubeType has been uninstalled.", MB_OK | MB_ICONINFORMATION);
        }
    }
    0
}

/// Whether a name beside the install folder is the updater's: its downloads
/// (`.CubeType-updates`), and a staged update, old copies or locks (Rune's
/// `beside`, `.CubeType.<what>`). Anything else there is left alone.
fn updater_leftover(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name == ".cubetype-updates" || name == ".cubetype.install.lock" || name == ".cubetype.stage.lock" {
        return true;
    }
    let Some(what) = name.strip_prefix(".cubetype.") else { return false };
    ["ready-", "staging-", "old-", "failed-", "repair-"].iter().any(|p| what.starts_with(p))
}

/// Asks a running CubeType (another process than this one) to quit, closing
/// its settings window too, and waits until it has. Returns whether none is
/// running.
fn quit_running() -> bool {
    let (class, title) = (wide(crate::CLASS_NAME), wide(settings_ui::TITLE));
    // SAFETY: FindWindowW with NUL-terminated strings.
    let tray = || unsafe { FindWindowW(class.as_ptr(), null()) };
    // SAFETY: as above.
    let settings = unsafe { FindWindowW(null(), title.as_ptr()) };
    if !settings.is_null() && !ours(settings) {
        // SAFETY: posting to a window that was just found.
        unsafe { PostMessageW(settings, WM_CLOSE, 0, 0) };
    }
    let running = tray();
    if running.is_null() {
        return true;
    }
    // SAFETY: as above.
    unsafe { PostMessageW(running, WM_CLOSE, 0, 0) };
    let start = Instant::now();
    while start.elapsed() < QUIT_WAIT {
        std::thread::sleep(Duration::from_millis(100));
        if tray().is_null() {
            return true;
        }
    }
    false
}

/// Whether the window is this process's own.
fn ours(hwnd: HWND) -> bool {
    let mut pid = 0;
    // SAFETY: a window handle and somewhere to put its process id.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid == std::process::id()
}

/// A hidden command that deletes CubeType's file once this program has
/// exited, as Windows won't delete a running one, and its folder too if
/// that's the Programs one. None if its path can't be given to cmd.
fn deleter(exe: &Path) -> Option<std::process::Command> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let quoted = |p: &Path| {
        let p = p.display().to_string();
        // cmd would read these as its own.
        (!p.contains(['"', '%'])).then(|| format!("\"{p}\""))
    };
    let delete = match exe.parent().filter(|_| place() == Place::Home) {
        Some(folder) => format!("rmdir /s /q {}", quoted(folder)?),
        None => format!("del /f /q {}", quoted(exe)?),
    };
    // A couple of seconds' wait (ping, as there's no console for timeout)
    // for this program to exit; cmd /c drops the outer quotes. Run from
    // elsewhere, as cmd can't remove the folder it's in.
    let mut command = std::process::Command::new("cmd");
    command
        .raw_arg(format!("/d /c \"ping -n 3 127.0.0.1 >nul & {delete}\""))
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW);
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::updater_leftover;

    #[test]
    fn uninstall_takes_only_the_updaters_files() {
        for name in [".CubeType-updates", ".CubeType.ready-ab12-40-1", ".CubeType.old-40", ".cubetype.staging-40-2", ".CubeType.install.lock"] {
            assert!(updater_leftover(name), "{name}");
        }
        for name in ["CubeType", ".CubeType.backup", ".CubeType.readme", "Other", ".CubeTypeX.old-1"] {
            assert!(!updater_leftover(name), "{name}");
        }
    }
}
