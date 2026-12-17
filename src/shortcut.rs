//! CubeType's shortcut in the current user's Start menu programs, so it can
//! be found by searching for it. There's no installer to put it there, so
//! CubeType adds it itself (`install`).

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

fn path() -> Result<PathBuf, String> {
    let roaming = std::env::var_os("APPDATA").ok_or("couldn't find the Start menu folder")?;
    Ok(PathBuf::from(roaming).join(r"Microsoft\Windows\Start Menu\Programs\CubeType.lnk"))
}

/// Adds the shortcut, to CubeType's file where it is now, or takes it out.
pub fn set(enabled: bool) -> Result<(), String> {
    let lnk = path()?;
    if !enabled {
        return match std::fs::remove_file(&lnk) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("couldn't take CubeType out of the Start menu: {e}"))
            }
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // SAFETY: COM is started for this call and stopped after it, and the
    // shell link is released before that.
    unsafe {
        // Fails harmlessly if this thread already uses another model.
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = write(&exe, &lnk);
        if com {
            CoUninitialize();
        }
        result.map_err(|e| format!("couldn't add CubeType to the Start menu: {}", e.message()))
    }
}

unsafe fn write(exe: &Path, lnk: &Path) -> windows::core::Result<()> {
    // SAFETY: the caller started COM; the strings outlive the calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetDescription(&HSTRING::from("Types out the clipboard"))?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(lnk), true)
    }
}
