//! Starting CubeType when you sign in to Windows: a value under the current
//! user's `Run` key naming CubeType's own file.

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};

use crate::wide;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager's Startup apps page keeps what it has turned off.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "CubeType";

/// Whether CubeType starts at sign-in.
pub fn enabled() -> bool {
    let (run, name) = (wide(RUN), wide(NAME));
    // SAFETY: the strings are NUL-terminated; with no buffer it only checks
    // the value is there.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            run.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    err == ERROR_SUCCESS
}

/// Turns starting at sign-in on (for CubeType's file where it is now) or off.
pub fn set(enabled: bool) -> Result<(), String> {
    let (run, approved, name) = (wide(RUN), wide(APPROVED), wide(NAME));
    if !enabled {
        // SAFETY: the strings are NUL-terminated and outlive the call.
        let err = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, run.as_ptr(), name.as_ptr()) };
        return match err {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            e => Err(format!("couldn't stop CubeType starting with Windows (error {e})")),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let command = wide(&format!("\"{}\"", exe.display()));
    // SAFETY: the strings are NUL-terminated and outlive the call; the
    // data's length is in bytes, NUL included.
    let err = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            run.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            command.as_ptr().cast(),
            (command.len() * 2) as u32,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(format!("couldn't make CubeType start with Windows (error {err})"));
    }
    // Undo a "Disabled" from Task Manager, which would otherwise win.
    // SAFETY: as above.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, approved.as_ptr(), name.as_ptr()) };
    Ok(())
}
