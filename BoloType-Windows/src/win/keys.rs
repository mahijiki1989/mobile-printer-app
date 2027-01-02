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
    [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_SHIFT].iter().any(|&k| unsafe { GetAsyncKeyState(k as i32) } as u16 & 0x8000 != 0)
}

/// Ctrl+V.
pub fn send_paste() -> bool {
    let v = [
        key(VK_CONTROL, 0, 0),
        key(0x56, 0, 0),
        key(0x56, 0, KEYEVENTF_KEYUP),
        key(VK_CONTROL, 0, KEYEVENTF_KEYUP),
    ];
    unsafe { SendInput(v.len() as u32, v.as_ptr(), std::mem::size_of::<INPUT>() as i32) == v.len() as u32 }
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

/// The clipboard, saved while dictation pastes through it, and put back after.
pub mod clip {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{GlobalFree, HWND};
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;

    pub type Saved = Vec<(u32, Vec<u8>)>;

    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Mutex;

    /// The text being pasted: given to the app only when it asks (delayed rendering), so we know it took it.
    static PASTE: Mutex<String> = Mutex::new(String::new());
    static TAKEN: AtomicBool = AtomicBool::new(true);
    /// The clipboard's sequence number after our last change: another one means the user copied something.
    static OUR_SEQ: AtomicU32 = AtomicU32::new(0);

    pub fn taken() -> bool {
        TAKEN.load(Ordering::SeqCst)
    }

    /// The clipboard was changed by someone else since we last put text on it.
    pub fn changed_by_user() -> bool {
        unsafe { GetClipboardSequenceNumber() != OUR_SEQ.load(Ordering::SeqCst) }
    }

    fn utf16z(text: &str) -> Vec<u8> {
        let mut u: Vec<u8> = Vec::with_capacity(text.len() * 2 + 2);
        for c in text.encode_utf16().chain(std::iter::once(0)) {
            u.extend_from_slice(&c.to_le_bytes());
        }
        u
    }

    /// WM_RENDERFORMAT: an app asks for the text (the clipboard is open by it).
    pub fn render(format: u32) {
        if format != 13 {
            return;
        }
        let t = PASTE.lock().map(|t| t.clone()).unwrap_or_default();
        unsafe {
            put(13, &utf16z(&t));
            OUR_SEQ.store(GetClipboardSequenceNumber(), Ordering::SeqCst);
        }
        TAKEN.store(true, Ordering::SeqCst);
    }

    /// WM_RENDERALLFORMATS: we are going away while owning the clipboard.
    pub fn render_all(owner: HWND) {
        unsafe {
            if OpenClipboard(owner) != 0 {
                if GetClipboardOwner() == owner {
                    render(13);
                }
                CloseClipboard();
            }
        }
    }

    /// OLE's private formats point into the program that copied: saved as bytes they would break.
    fn skip(f: u32) -> bool {
        if matches!(f, 2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E) {
            return true; // GDI handles, not memory: their data is also offered as memory formats (CF_DIB, ...)
        }
        if f < 0xC000 {
            return false;
        }
        let mut b = [0u16; 128];
        let n = unsafe { GetClipboardFormatNameW(f, b.as_mut_ptr(), b.len() as i32) };
        let name = String::from_utf16_lossy(&b[..n.max(0) as usize]);
        matches!(name.as_str(), "DataObject" | "Ole Private Data" | "OwnerLink" | "ObjectLink" | "Link Source" | "Embed Source" | "Object Descriptor" | "Link Source Descriptor" | "Embedded Object")
    }

    fn open(owner: HWND) -> bool {
        for _ in 0..20 {
            if unsafe { OpenClipboard(owner) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    /// Everything on the clipboard that is plain memory (text, files, pictures as DIB, HTML, ...).
    pub fn save(owner: HWND) -> Option<Saved> {
        if !open(owner) {
            return None;
        }
        let mut out = Vec::new();
        unsafe {
            let mut f = EnumClipboardFormats(0);
            while f != 0 {
                if !skip(f) {
                    let h = GetClipboardData(f);
                    if !h.is_null() {
                        let n = GlobalSize(h as _);
                        let p = GlobalLock(h as _) as *const u8;
                        if !p.is_null() && n > 0 && n < 256 << 20 {
                            out.push((f, std::slice::from_raw_parts(p, n).to_vec()));
                        }
                        if !p.is_null() {
                            GlobalUnlock(h as _);
                        }
                    }
                }
                f = EnumClipboardFormats(f);
            }
            CloseClipboard();
        }
        Some(out)
    }

    unsafe fn put(f: u32, data: &[u8]) {
        let h = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
        if h.is_null() {
            return;
        }
        let p = GlobalLock(h) as *mut u8;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            GlobalUnlock(h);
        }
        if SetClipboardData(f, h as _).is_null() {
            GlobalFree(h);
        }
    }

    pub fn restore(owner: HWND, saved: &Saved) {
        if !open(owner) {
            return;
        }
        unsafe {
            EmptyClipboard();
            for (f, d) in saved {
                put(*f, d);
            }
            CloseClipboard();
            OUR_SEQ.store(GetClipboardSequenceNumber(), Ordering::SeqCst);
        }
    }

    /// Puts `text` on the clipboard, kept out of the clipboard history (Win+V) and the cloud clipboard.
    pub fn set_text(owner: HWND, text: &str) -> bool {
        if !open(owner) {
            return false;
        }
        if let Ok(mut t) = PASTE.lock() {
            *t = text.to_string();
        }
        TAKEN.store(false, Ordering::SeqCst);
        unsafe {
            EmptyClipboard();
            SetClipboardData(13, null_mut()); // CF_UNICODETEXT, given on WM_RENDERFORMAT
            let name = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
            let ex = RegisterClipboardFormatW(name("ExcludeClipboardContentFromMonitorProcessing").as_ptr());
            let hist = RegisterClipboardFormatW(name("CanIncludeInClipboardHistory").as_ptr());
            let cloud = RegisterClipboardFormatW(name("CanUploadToCloudClipboard").as_ptr());
            if ex != 0 {
                put(ex, &[0]);
            }
            if hist != 0 {
                put(hist, &0u32.to_le_bytes());
            }
            if cloud != 0 {
                put(cloud, &0u32.to_le_bytes());
            }
            CloseClipboard();
            OUR_SEQ.store(GetClipboardSequenceNumber(), Ordering::SeqCst);
        }
        true
    }
}
