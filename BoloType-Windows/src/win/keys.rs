//! Typing into the app in front (SendInput, Unicode), and finding out which app that is.

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The top-level window of the app in front.
pub fn front() -> HWND {
    unsafe {
        let f = GetForegroundWindow();
        if f.is_null() {
            return f;
        }
        let r = GetAncestor(f, GA_ROOTOWNER);
        if r.is_null() { f } else { r }
    }
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The window with the keyboard focus inside the app in front (for knowing whether it is still the same field).
pub fn focus_of(top: HWND) -> HWND {
    unsafe {
        let tid = GetWindowThreadProcessId(top, null_mut());
        let mut gi: GUITHREADINFO = std::mem::zeroed();
        gi.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(tid, &mut gi) != 0 && !gi.hwndFocus.is_null() {
            gi.hwndFocus
        } else {
            top
        }
    }
}

/// Whether text can be typed into this window: not the desktop, the taskbar or nothing.
pub fn can_type_into(h: HWND) -> bool {
    if h.is_null() {
        return false;
    }
    let c = class_name(h);
    !matches!(c.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow")
        && !c.starts_with("BoloType")
}

pub fn minimized(h: HWND) -> bool {
    unsafe { IsIconic(h) != 0 || IsWindow(h) == 0 }
}

/// A modifier key is down: typed letters would become shortcuts, so typing waits.
pub fn modifiers_down() -> bool {
    [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|&k| unsafe { GetAsyncKeyState(k as i32) } as u16 & 0x8000 != 0)
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

/// Erases `erase` characters before the cursor, then types `text`. False if Windows did not take all of it (the app
/// in front runs as administrator, for example).
pub fn send(erase: usize, text: &str) -> bool {
    let mut v = Vec::with_capacity(erase * 2 + text.len() * 2);
    for _ in 0..erase {
        v.push(key(VK_BACK, 0, 0));
        v.push(key(VK_BACK, 0, KEYEVENTF_KEYUP));
    }
    for u in text.encode_utf16() {
        v.push(key(0, u, KEYEVENTF_UNICODE));
        v.push(key(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    let mut ok = true;
    for part in v.chunks(400) {
        let n = unsafe { SendInput(part.len() as u32, part.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        if n as usize != part.len() {
            ok = false;
            break;
        }
    }
    ok
}
