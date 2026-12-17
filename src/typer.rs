//! Reads the clipboard's text and types it into the window in front, one
//! key at a time with `SendInput`.
//!
//! Each character is pressed on the keyboard layout of the window it's going
//! to, with Shift or AltGr where it needs them, so it arrives as real key
//! presses: remote desktops, virtual machine consoles and boxes that watch
//! the keys all take those. Characters the layout has no key for (or only a
//! dead key, which would wait to join the next one) are sent as Unicode
//! instead.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC,
    MapVirtualKeyExW, SendInput, VIRTUAL_KEY, VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_TAB, VkKeyScanExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

const CF_UNICODETEXT: u32 = 13;

/// How typing ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// Escape was pressed, or it was stopped from the tray.
    Stopped,
    /// Another window came to the front, which the rest isn't meant for.
    WindowChanged,
}

impl Outcome {
    pub const ALL: [Outcome; 3] = [Outcome::Done, Outcome::Stopped, Outcome::WindowChanged];
}

pub enum Report {
    /// How many percent have been typed.
    Progress(u8),
    Finished(Outcome),
}

/// The clipboard's text, or `None` if it has none.
pub fn clipboard(hwnd: HWND) -> Option<String> {
    // Another app may have it open for a moment.
    // SAFETY: plain Win32 calls; the clipboard is closed again below.
    let opened = (0..10).any(|_| {
        let opened = unsafe { OpenClipboard(hwnd) } != 0;
        if !opened {
            std::thread::sleep(Duration::from_millis(10));
        }
        opened
    });
    if !opened {
        return None;
    }
    // SAFETY: CF_UNICODETEXT data is a NUL-terminated UTF-16 string, locked
    // while it's read; the clipboard owns the handle.
    let text = unsafe {
        let handle: HANDLE = GetClipboardData(CF_UNICODETEXT);
        let ptr = if handle.is_null() { std::ptr::null() } else { GlobalLock(handle as HGLOBAL) as *const u16 };
        let text = (!ptr.is_null()).then(|| {
            let len = (0..).take_while(|&i| *ptr.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        });
        if !ptr.is_null() {
            GlobalUnlock(handle as HGLOBAL);
        }
        CloseClipboard();
        text
    };
    text.filter(|t| !normalize(t).is_empty())
}

/// What gets typed: every line break as one Enter, and other control
/// characters (which have no key) left out.
pub fn normalize(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Types `text` on its own thread, into whichever window is in front once
/// the hotkey's keys are let go (`hotkey_vk` is its key, besides Ctrl, Alt,
/// Shift and Win). `stop` stops it, as does Escape.
pub fn start(
    text: Vec<char>,
    delay: Duration,
    hotkey_vk: Option<u16>,
    stop: Arc<AtomicBool>,
    report: impl Fn(Report) + Send + 'static,
) {
    std::thread::spawn(move || {
        let outcome = run(&text, delay, hotkey_vk, &stop, &report);
        report(Report::Finished(outcome));
    });
}

fn run(
    text: &[char],
    delay: Duration,
    hotkey_vk: Option<u16>,
    stop: &AtomicBool,
    report: &impl Fn(Report),
) -> Outcome {
    // Held keys would change what's typed: Alt + "a" isn't "a".
    let deadline = Instant::now() + Duration::from_secs(3);
    let held = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].into_iter().chain(hotkey_vk);
    let held: Vec<VIRTUAL_KEY> = held.collect();
    while held.iter().any(|&vk| down(vk)) && Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // SAFETY: plain Win32 queries.
    let (target, layout) = unsafe {
        let target = GetForegroundWindow();
        (target, GetKeyboardLayout(GetWindowThreadProcessId(target, std::ptr::null_mut())))
    };
    // Caps Lock would swap the case of every letter; it's put back after.
    // SAFETY: as above.
    let caps = unsafe { GetKeyState(i32::from(VK_CAPITAL)) } & 1 != 0;
    if caps {
        send(&tap(VK_CAPITAL, layout));
    }
    let mut percent = 0;
    let mut outcome = Outcome::Done;
    for (i, &c) in text.iter().enumerate() {
        if stop.load(Ordering::Relaxed) || down(VK_ESCAPE) {
            outcome = Outcome::Stopped;
            break;
        }
        // SAFETY: as above.
        if unsafe { GetForegroundWindow() } != target {
            outcome = Outcome::WindowChanged;
            break;
        }
        send(&strokes(c, layout));
        let now = ((i + 1) * 100 / text.len()) as u8;
        if now != percent {
            percent = now;
            report(Report::Progress(percent));
        }
        std::thread::sleep(delay);
    }
    if caps {
        send(&tap(VK_CAPITAL, layout));
    }
    outcome
}

/// Taps a key that does nothing while the hotkey's Alt or Win is held, so
/// letting go of them doesn't open the window's menu bar or the Start menu:
/// the hotkey's own key never reached the window, which would see Alt or
/// Win pressed on its own.
pub fn mask_menu_key() {
    if down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN) {
        // 0xE8 is unassigned (AutoHotkey uses it the same way).
        send(&[keyboard(0xe8, 0, 0), keyboard(0xe8, 0, KEYEVENTF_KEYUP)]);
    }
}

fn down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: a plain query.
    unsafe { GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000 != 0 }
}

fn send(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    // SAFETY: a slice of initialised INPUTs, with their size.
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

/// The key presses that type `c`.
fn strokes(c: char, layout: HKL) -> Vec<INPUT> {
    match c {
        '\n' => return tap(VK_RETURN, layout),
        '\t' => return tap(VK_TAB, layout),
        _ => {}
    }
    let Some((vk, shift)) = mapped(c, layout) else {
        let mut units = [0; 2];
        return c
            .encode_utf16(&mut units)
            .iter()
            .flat_map(|&u| [unicode(u, false), unicode(u, true)])
            .collect();
    };
    // Shift is 1, Ctrl 2 and Alt 4 (Ctrl and Alt together being AltGr).
    let mods: Vec<VIRTUAL_KEY> = [(1, VK_LSHIFT), (2, VK_LCONTROL), (4, VK_LMENU)]
        .into_iter()
        .filter(|(bit, _)| shift & bit != 0)
        .map(|(_, vk)| vk)
        .collect();
    let mut inputs: Vec<INPUT> = mods.iter().map(|&m| key(m, false, layout)).collect();
    inputs.extend(tap(vk, layout));
    inputs.extend(mods.iter().rev().map(|&m| key(m, true, layout)));
    inputs
}

/// The key and the Shift, Ctrl and Alt state that type `c` on `layout`, if
/// it has a key for it that isn't dead.
fn mapped(c: char, layout: HKL) -> Option<(VIRTUAL_KEY, u8)> {
    let mut units = [0; 2];
    let [unit] = c.encode_utf16(&mut units) else { return None };
    // SAFETY: plain queries of the layout.
    let scan = unsafe { VkKeyScanExW(*unit, layout) } as u16;
    let (vk, shift) = (scan & 0xff, (scan >> 8) as u8);
    // No key, or one that needs more than Shift and AltGr (Ctrl or Alt
    // alone would be a shortcut).
    if vk == 0xff || !matches!(shift, 0 | 1 | 6 | 7) {
        return None;
    }
    // SAFETY: as above.
    let dead = unsafe { MapVirtualKeyExW(u32::from(vk), MAPVK_VK_TO_CHAR, layout) } & 0x8000_0000 != 0;
    (!dead).then_some((vk, shift))
}

fn tap(vk: VIRTUAL_KEY, layout: HKL) -> Vec<INPUT> {
    vec![key(vk, false, layout), key(vk, true, layout)]
}

fn key(vk: VIRTUAL_KEY, up: bool, layout: HKL) -> INPUT {
    // The scan code too, for what reads the keyboard below the key codes:
    // remote desktops, virtual machines, games.
    // SAFETY: a plain query of the layout.
    let scan = unsafe { MapVirtualKeyExW(u32::from(vk), MAPVK_VK_TO_VSC, layout) } as u16;
    keyboard(vk, scan, if up { KEYEVENTF_KEYUP } else { 0 })
}

fn unicode(unit: u16, up: bool) -> INPUT {
    keyboard(0, unit, KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 })
}

fn keyboard(vk: VIRTUAL_KEY, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_each_line_break_as_one_enter() {
        let typed: String = normalize("a\r\nb\rc\nd\te\u{7}f").into_iter().collect();
        assert_eq!(typed, "a\nb\nc\nd\tef");
        assert!(normalize("\u{0}\u{1b}").is_empty());
    }
}
