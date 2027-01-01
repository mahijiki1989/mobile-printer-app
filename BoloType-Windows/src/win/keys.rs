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

/// The foreground window itself (it may be an owned popup of an app's main window).
pub fn raw_front() -> HWND {
    unsafe { GetForegroundWindow() }
}

/// The top-level window of `h`.
pub fn root(h: HWND) -> HWND {
    if h.is_null() {
        return h;
    }
    let r = unsafe { GetAncestor(h, GA_ROOTOWNER) };
    if r.is_null() { h } else { r }
}

/// The window with the keyboard focus in the foreground thread, or null if unknown.
pub fn focus_now() -> HWND {
    unsafe {
        let mut gi: GUITHREADINFO = std::mem::zeroed();
        gi.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(0, &mut gi) != 0 { gi.hwndFocus } else { null_mut() }
    }
}

/// Whether the app of window `h` runs with more rights than we do (as administrator): Windows then drops our typing
/// without saying so.
pub fn elevated_above_us(h: HWND) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::*;
    unsafe fn level(token: HANDLE) -> Option<u32> {
        let mut buf = [0u8; 256];
        let mut n = 0u32;
        if GetTokenInformation(token, TokenIntegrityLevel, buf.as_mut_ptr() as _, buf.len() as u32, &mut n) == 0 {
            return None;
        }
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid) as u32;
        if count == 0 {
            return None;
        }
        Some(*GetSidSubAuthority(sid, count - 1))
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == 0 {
            return false;
        }
        let mut mine: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut mine) == 0 {
            return false;
        }
        let my = level(mine);
        CloseHandle(mine);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return false;
        }
        let mut tok: HANDLE = null_mut();
        let ok = OpenProcessToken(p, TOKEN_QUERY, &mut tok) != 0;
        CloseHandle(p);
        if !ok {
            // A process we may not even inspect: from a normal process that means an administrator one.
            return my.is_some_and(|m| m < 0x3000);
        }
        let their = level(tok);
        CloseHandle(tok);
        matches!((my, their), (Some(m), Some(t)) if t > m)
    }
}

/// The taskbar, tray and its menus: touching them does not mean leaving the app being typed into.
pub fn is_shell(h: HWND) -> bool {
    matches!(class_name(h).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" | "#32768")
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
        let scan = unsafe { MapVirtualKeyW(VK_BACK as u32, MAPVK_VK_TO_VSC) } as u16;
        v.push(key(VK_BACK, scan, 0));
        v.push(key(VK_BACK, scan, KEYEVENTF_KEYUP));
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
