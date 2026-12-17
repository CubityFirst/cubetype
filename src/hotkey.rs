//! The global hotkey, written like "Alt + Shift + V", and registered with
//! `RegisterHotKey` on the tray's window.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};

/// The id `WM_HOTKEY` comes with.
pub const ID: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: HOT_KEY_MODIFIERS,
    pub vk: u16,
}

/// Keys other than letters, digits and F1 to F24, by name.
const NAMED: &[(&str, u16)] = &[
    ("Space", 0x20),
    ("Enter", 0x0d),
    ("Tab", 0x09),
    ("Insert", 0x2d),
    ("Delete", 0x2e),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Pause", 0x13),
    ("ScrollLock", 0x91),
];

impl Hotkey {
    pub fn parse(s: &str) -> Result<Self, String> {
        let invalid = || format!("\"{s}\" isn't a hotkey (expected e.g. \"{}\")", crate::settings::DEFAULT_HOTKEY);
        let mut mods = 0;
        let mut vk = None;
        for part in s.split('+').map(str::trim) {
            let lower = part.to_ascii_lowercase();
            let m = match lower.as_str() {
                "ctrl" | "control" => MOD_CONTROL,
                "alt" => MOD_ALT,
                "shift" => MOD_SHIFT,
                "win" | "windows" | "super" => MOD_WIN,
                _ => 0,
            };
            if m != 0 {
                mods |= m;
                continue;
            }
            if vk.is_some() {
                return Err(invalid());
            }
            vk = Some(key(part).ok_or_else(invalid)?);
        }
        // A key on its own would stop it being typed anywhere else.
        match vk {
            Some(vk) if mods != 0 => Ok(Self { mods, vk }),
            _ => Err(invalid()),
        }
    }

    pub fn register(self, hwnd: HWND) -> bool {
        // SAFETY: our own window; MOD_NOREPEAT so holding it types once.
        unsafe { RegisterHotKey(hwnd, ID, self.mods | MOD_NOREPEAT, u32::from(self.vk)) != 0 }
    }

    /// Whether no other app has it, found by registering it for a moment.
    pub fn available(self) -> bool {
        let free = self.register(std::ptr::null_mut());
        if free {
            Self::unregister(std::ptr::null_mut());
        }
        free
    }

    pub fn unregister(hwnd: HWND) {
        // SAFETY: as above; harmless if it isn't registered.
        unsafe { UnregisterHotKey(hwnd, ID) };
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (m, name) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
            if self.mods & m != 0 {
                write!(f, "{name} + ")?;
            }
        }
        match self.vk {
            0x30..=0x39 | 0x41..=0x5a => write!(f, "{}", char::from(self.vk as u8)),
            0x70..=0x87 => write!(f, "F{}", self.vk - 0x6f),
            vk => {
                let name = NAMED.iter().find(|(_, v)| *v == vk).map_or("?", |(n, _)| n);
                write!(f, "{name}")
            }
        }
    }
}

fn key(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    match upper.as_bytes() {
        [c @ (b'A'..=b'Z' | b'0'..=b'9')] => return Some(u16::from(*c)),
        [b'F', rest @ ..] if !rest.is_empty() => {
            if let Some(n) = std::str::from_utf8(rest).ok().and_then(|n| n.parse::<u16>().ok())
                && (1..=24).contains(&n)
            {
                return Some(0x6f + n);
            }
        }
        _ => {}
    }
    NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, vk)| *vk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_hotkeys() {
        let h = Hotkey::parse("alt+shift + v").unwrap();
        assert_eq!(h, Hotkey { mods: MOD_ALT | MOD_SHIFT, vk: b'V'.into() });
        assert_eq!(h.to_string(), "Alt + Shift + V");
        assert_eq!(Hotkey::parse("Shift + Ctrl + F12").unwrap().to_string(), "Ctrl + Shift + F12");
        assert_eq!(Hotkey::parse("Win+pageup").unwrap().to_string(), "Win + PageUp");
    }

    #[test]
    fn refuses_what_isnt_a_hotkey() {
        for s in ["V", "Ctrl + Alt", "Ctrl + V + B", "Ctrl + F25", "Ctrl + Banana", ""] {
            assert!(Hotkey::parse(s).is_err(), "{s}");
        }
    }
}
