//! The tray icon, via `Shell_NotifyIconW`, and its menu. The hidden window
//! that receives its messages is `main`'s.

use std::ptr::null;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, DestroyIcon, DestroyMenu,
    GetCursorPos, GetSystemMetrics, HICON, MF_SEPARATOR,
    MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow, SetMenuDefaultItem, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};

use crate::icon::{self, Look};
use crate::wide;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    size: u32,
    look: Look,
    tip: String,
    callback: u32,
}

impl Tray {
    /// Adds the icon, which sends `callback` to `hwnd` when it's clicked.
    pub fn new(hwnd: HWND, callback: u32, tip: String) -> Result<Self, String> {
        // SAFETY: a plain query.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as u32;
        let tray = Self { hwnd, icon: make_icon(size, Look::Idle), size, look: Look::Idle, tip, callback };
        if !tray.notify(NIM_ADD) {
            return Err("couldn't add the tray icon".into());
        }
        Ok(tray)
    }

    /// Adds the icon again, after Explorer restarts.
    pub fn readd(&self) {
        self.notify(NIM_ADD);
    }

    pub fn set_look(&mut self, look: Look) {
        if look == self.look {
            return;
        }
        self.look = look;
        let old = self.icon;
        self.icon = make_icon(self.size, look);
        self.notify(NIM_MODIFY);
        // SAFETY: ours, and the shell has been given the new one.
        unsafe { DestroyIcon(old) };
    }

    pub fn set_tip(&mut self, tip: String) {
        if tip != self.tip {
            self.tip = tip;
            self.notify(NIM_MODIFY);
        }
    }

    /// Shows a notification from the icon; `warning` for what went wrong.
    pub fn balloon(&self, title: &str, text: &str, warning: bool) {
        let mut nid = self.data();
        nid.uFlags = NIF_INFO;
        copy(&mut nid.szInfoTitle, title);
        copy(&mut nid.szInfo, text);
        nid.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        // SAFETY: a filled-in NOTIFYICONDATAW for our icon.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    fn data(&self) -> NOTIFYICONDATAW {
        // SAFETY: NOTIFYICONDATAW is plain data; zeroed is a valid start.
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid
    }

    fn notify(&self, action: u32) -> bool {
        let mut nid = self.data();
        if action != NIM_DELETE {
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = self.callback;
            nid.hIcon = self.icon;
            copy(&mut nid.szTip, &self.tip);
        }
        // SAFETY: as above.
        unsafe { Shell_NotifyIconW(action, &nid) != 0 }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.notify(NIM_DELETE);
        // SAFETY: ours, and no longer shown.
        unsafe { DestroyIcon(self.icon) };
    }
}

/// Copies `s` into a fixed-size UTF-16 field, cut short to leave its NUL.
fn copy(field: &mut [u16], s: &str) {
    let max = field.len() - 1;
    for (dst, src) in field.iter_mut().zip(s.encode_utf16().take(max).chain(Some(0))) {
        *dst = src;
    }
}

fn make_icon(size: u32, look: Look) -> HICON {
    let rgba = icon::rgba(size, look);
    // 32-bit icons take BGRA colour bits plus a 1-bit AND mask (unused with alpha).
    let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let mask = vec![0u8; (size * size / 8) as usize];
    // SAFETY: buffers are the sizes CreateIcon expects for these dimensions.
    unsafe {
        CreateIcon(GetModuleHandleW(null()), size as i32, size as i32, 1, 32, mask.as_ptr(), bgra.as_ptr())
    }
}

/// What the menu was opened with.
pub struct Menu {
    /// Typing or counting down, so the first item stops it.
    pub busy: bool,
    pub countdown: u8,
    /// A downloaded update's version, to restart into.
    pub update: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Type the clipboard after the countdown, or stop typing.
    Type,
    Settings,
    /// Quit into the downloaded update.
    Update,
    Quit,
}

const TYPE: usize = 1;
const SETTINGS: usize = 2;
const QUIT: usize = 3;
const UPDATE: usize = 4;

/// Shows the menu at the pointer and returns what was picked.
pub fn show_menu(hwnd: HWND, menu: &Menu) -> Option<Command> {
    let first = if menu.busy {
        "Stop typing".to_string()
    } else {
        format!("Type clipboard in {} s", menu.countdown)
    };
    // SAFETY: the standard popup-menu sequence on our own window.
    let cmd = unsafe {
        let popup = CreatePopupMenu();
        AppendMenuW(popup, MF_STRING, TYPE, wide(&first).as_ptr());
        // In bold: what a left-click does.
        SetMenuDefaultItem(popup, TYPE as u32, 0);
        AppendMenuW(popup, MF_STRING, SETTINGS, wide("Settings\u{2026}").as_ptr());
        if let Some(version) = &menu.update {
            AppendMenuW(popup, MF_STRING, UPDATE, wide(&format!("Restart to update to {version}")).as_ptr());
        }
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        AppendMenuW(popup, MF_STRING, QUIT, wide("Quit CubeType").as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Needed so the menu closes when clicking elsewhere.
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(popup, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(popup);
        cmd as usize
    };
    match cmd {
        TYPE => Some(Command::Type),
        SETTINGS => Some(Command::Settings),
        UPDATE => Some(Command::Update),
        QUIT => Some(Command::Quit),
        _ => None,
    }
}
