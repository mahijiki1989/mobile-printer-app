//! The Windows app: a floating bubble over all windows and a tray icon. Click the bubble (or Ctrl+Alt+Space) and
//! speak: the words are typed where the cursor is, in whatever app is in front. If that app is minimized or another
//! one comes to the front, typing stops; what was typed stays.

mod audio;
mod draw;
mod keys;

use crate::engine::{self, Cmd, Mode, Out};
use crate::typer;
use draw::{Face, Look, Mask};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const MAIN_CLASS: &str = "BoloTypeMain";
const BUBBLE_CLASS: &str = "BoloTypeBubble";
const WM_ENGINE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_SHOW: u32 = WM_APP + 3;
const TICK: usize = 1;
const HOTKEY: i32 = 1;
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

const HELP: &str = "BoloType \u{2014} bolo aur likho (bina internet)\n\n\
1. Jahan likhna hai (Word, Notepad, browser, WhatsApp...) wahan click karo, taaki cursor wahan aa jaaye.\n\
2. Bubble dabao (ya Ctrl + Alt + Space) aur bolte raho. Chup rahoge toh bhi sunta rahega; phir bologe toh aage likhega.\n\
3. Band karna ho toh bubble phir dabao.\n\n\
\u{2022} App minimize karoge ya doosra app khologe, toh likhna apne aap ruk jaayega. Jo likha hai woh rahega.\n\
\u{2022} Wapas likhna ho: app kholo, jahan likhna hai wahan click karo, bubble dabao.\n\
\u{2022} Bubble ko kheench ke kahin bhi rakh sakte ho. Right-click: bhasha (Hindi / English / Auto) aur baaki options.\n\
\u{2022} Admin wale apps (jaise Task Manager) mein Windows typing nahi karne deta.\n\
\u{2022} Mic se awaaz na aaye: Settings > Privacy > Microphone mein \"desktop apps\" ko allow karo.";

const ONLINE_HELP: &str = "Online engine: Whisper Large-v3 (Groq par, free)\n\n\
1. OK dabao: browser mein console.groq.com/keys khulega.\n\
2. Google ya email se free account banao.\n\
3. \"Create API Key\" dabao, key copy karo (Ctrl+C).\n\
4. BoloType bubble pe right-click > \"Online key daalo\" dabao.\n\n\
Phir jab internet hoga, aap ke har bole hue sentence ko Whisper aur achha likhega (offline wala turant likhta hai, Whisper ~1 second mein use sudhaar deta hai). Internet nahi hoga toh offline engine hi likhega.\n\n\
Aapki awaaz sirf tab Groq ko jaati hai jab online engine ON ho.";

/// The text on the clipboard.
fn clipboard_text() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT as u32);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h as _) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 4096 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h as _);
            }
        }
        CloseClipboard();
        out
    }
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_w(dst: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..v.len()].copy_from_slice(&v);
    dst[v.len()] = 0;
}

/// Portable: settings live in "BoloType-data" next to the exe; only if that folder can't be written (Program Files),
/// in %APPDATA%\\BoloType.
fn data_dir() -> std::path::PathBuf {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("BoloType-data"))) {
            if std::fs::create_dir_all(&d).is_ok() && std::fs::write(d.join(".write-test"), b"ok").is_ok() {
                let _ = std::fs::remove_file(d.join(".write-test"));
                return d;
            }
        }
        let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let d = base.join("BoloType");
        let _ = std::fs::create_dir_all(&d);
        d
    })
    .clone()
}

fn log(msg: &str) {
    use std::io::Write;
    let p = data_dir().join("log.txt");
    if std::fs::metadata(&p).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{t} {msg}");
    }
}

struct Settings {
    mode: Mode,
    last_auto: &'static str,
    pos: Option<(i32, i32)>,
    hidden: bool,
    welcomed: bool,
    /// The online engine (Groq Whisper): the user's key, and whether to use it.
    online_key: String,
    use_online: bool,
}

impl Settings {
    fn path() -> std::path::PathBuf {
        data_dir().join("settings.ini")
    }

    fn load() -> Settings {
        let mut s = Settings { mode: Mode::Hindi, last_auto: "hi", pos: None, hidden: false, welcomed: false, online_key: String::new(), use_online: false };
        let text = std::fs::read_to_string(Self::path()).unwrap_or_default();
        let (mut x, mut y) = (None, None);
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "mode" => s.mode = Mode::from_key(v.trim()),
                "last_auto" => s.last_auto = if v.trim() == "en" { "en" } else { "hi" },
                "x" => x = v.trim().parse().ok(),
                "y" => y = v.trim().parse().ok(),
                "hidden" => s.hidden = v.trim() == "1",
                "welcomed" => s.welcomed = v.trim() == "1",
                "online_key" => s.online_key = v.trim().to_string(),
                "use_online" => s.use_online = v.trim() == "1",
                _ => {}
            }
        }
        if let (Some(x), Some(y)) = (x, y) {
            s.pos = Some((x, y));
        }
        s
    }

    fn save(&self) {
        let mut t = format!(
            "mode={}\nlast_auto={}\nhidden={}\nwelcomed={}\nuse_online={}\nonline_key={}\n",
            self.mode.key(),
            self.last_auto,
            self.hidden as u8,
            self.welcomed as u8,
            self.use_online as u8,
            self.online_key
        );
        if let Some((x, y)) = self.pos {
            t += &format!("x={x}\ny={y}\n");
        }
        let _ = std::fs::write(Self::path(), t);
    }
}

enum Ev {
    Engine(Out),
    MicError(u32, String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    Idle,
    Recording,
    Finishing,
}

struct Drag {
    sx: i32,
    sy: i32,
    wx: i32,
    wy: i32,
    moved: bool,
}

struct App {
    main: HWND,
    bubble: HWND,
    icon: HICON,
    tx: Sender<Cmd>,
    evtx: Sender<Ev>,
    evrx: Receiver<Ev>,
    s: Settings,
    wav: Option<String>,
    loaded: bool,
    load_failed: Option<String>,
    st: St,
    id: u32,
    mic: Option<audio::Mic>,
    target: HWND,
    /// The foreground window itself at the start, and the window with the keyboard focus then.
    target_raw: HWND,
    target_focus: HWND,
    /// The last app in front that can be typed into (for starting from the menu or the tray).
    last_app: HWND,
    in_menu: bool,
    /// The engine said the dictation is over; the last words may still wait to be typed.
    ended: bool,
    /// What this dictation typed, and what it should show.
    typed: String,
    want: String,
    lead: Option<bool>,
    last_field: (HWND, HWND),
    last_char: Option<char>,
    lang_now: &'static str,
    level: f32,
    /// Peak level since the last waveform step, and the waveform.
    peak: f32,
    wave: std::collections::VecDeque<f32>,
    wave_t: u32,
    spin: f32,
    since: Instant,
    scale: f32,
    badge: Option<(String, i32, Mask)>,
    drag: Option<Drag>,
    timer_on: bool,
    hotkey_ok: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app, unless it is already in use further up the stack (a modal loop re-entering).
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn badge_text(mode: Mode, lang: &str) -> &'static str {
    match mode {
        Mode::Hindi => "हि",
        Mode::English => "EN",
        Mode::Auto => {
            if lang == "en" { "A·EN" } else { "A·हि" }
        }
    }
}

unsafe fn text_mask(text: &str, px: i32) -> Mask {
    let screen = GetDC(null_mut());
    let mem = CreateCompatibleDC(screen);
    let face = w("Nirmala UI");
    let font = CreateFontW(-px, 0, 0, 0, FW_BOLD as i32, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32, (DEFAULT_PITCH | FF_SWISS) as u32, face.as_ptr());
    let oldf = SelectObject(mem, font);
    let t: Vec<u16> = text.encode_utf16().collect();
    let mut sz: SIZE = std::mem::zeroed();
    GetTextExtentPoint32W(mem, t.as_ptr(), t.len() as i32, &mut sz);
    let (mw, mh) = ((sz.cx + 2).max(1) as usize, sz.cy.max(1) as usize);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = mw as i32;
    bi.bmiHeader.biHeight = -(mh as i32);
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut core::ffi::c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let oldb = SelectObject(mem, bmp);
    SetTextColor(mem, 0x00FF_FFFF);
    SetBkMode(mem, TRANSPARENT as _);
    TextOutW(mem, 1, 0, t.as_ptr(), t.len() as i32);
    GdiFlush();
    let mut a = vec![0u8; mw * mh];
    if !bits.is_null() {
        let px = std::slice::from_raw_parts(bits as *const u32, mw * mh);
        for (o, v) in a.iter_mut().zip(px) {
            *o = ((v >> 16) & 255).max((v >> 8) & 255).max(v & 255) as u8;
        }
    }
    SelectObject(mem, oldb);
    SelectObject(mem, oldf);
    DeleteObject(bmp);
    DeleteObject(font);
    DeleteDC(mem);
    ReleaseDC(null_mut(), screen);
    Mask { w: mw, h: mh, a }
}

/// A 32-bit top-down DIB holding `px`.
unsafe fn dib(screen: HDC, n: usize, px: &[u32]) -> HBITMAP {
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = n as i32;
    bi.bmiHeader.biHeight = -(n as i32);
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut core::ffi::c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !bits.is_null() {
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, n * n);
    }
    bmp
}

unsafe fn update_layered(h: HWND, n: usize, px: &[u32]) {
    let screen = GetDC(null_mut());
    let mem = CreateCompatibleDC(screen);
    let bmp = dib(screen, n, px);
    let old = SelectObject(mem, bmp);
    let size = SIZE { cx: n as i32, cy: n as i32 };
    let src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    UpdateLayeredWindow(h, screen, null(), &size, mem, &src, 0, &blend, ULW_ALPHA);
    SelectObject(mem, old);
    DeleteObject(bmp);
    DeleteDC(mem);
    ReleaseDC(null_mut(), screen);
}

unsafe fn make_icon(n: usize) -> HICON {
    let look = Look { face: Face::Idle, level: 0.0, spin: 0.0, wave: Vec::new() };
    let mut px = draw::render(n, n as f32 / 56.0, &look, None);
    draw::unpremultiply(&mut px);
    let screen = GetDC(null_mut());
    let color = dib(screen, n, &px);
    ReleaseDC(null_mut(), screen);
    let mask = CreateBitmap(n as i32, n as i32, 1, 1, null());
    let ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&ii);
    DeleteObject(color);
    DeleteObject(mask);
    icon
}

/// If BoloType starts with Windows but the exe was moved, point the entry at this exe.
fn fix_startup_path() {
    if startup_on() {
        set_startup(true);
    }
}

fn startup_on() -> bool {
    let mut size = 0u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, w(RUN_KEY).as_ptr(), w("BoloType").as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) == ERROR_SUCCESS }
}

fn set_startup(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let v = w(&format!("\"{exe}\""));
            RegSetKeyValueW(HKEY_CURRENT_USER, w(RUN_KEY).as_ptr(), w("BoloType").as_ptr(), REG_SZ, v.as_ptr() as _, (v.len() * 2) as u32);
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, w(RUN_KEY).as_ptr(), w("BoloType").as_ptr());
        }
    }
}

fn work_area_at(x: i32, y: i32) -> Option<RECT> {
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL);
        if m.is_null() {
            return None;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(m, &mut mi) == 0 {
            return None;
        }
        Some(mi.rcWork)
    }
}

fn primary_work_area() -> RECT {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as _, 0) };
    if r.right <= r.left {
        r = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
    }
    r
}

impl App {
    fn n(&self) -> usize {
        draw::size(self.scale)
    }

    fn face(&self) -> Face {
        match self.st {
            St::Recording => Face::Recording,
            St::Finishing => Face::Finishing,
            St::Idle if !self.loaded && self.load_failed.is_none() => Face::Loading,
            St::Idle => Face::Idle,
        }
    }

    fn redraw(&mut self) {
        let text = badge_text(self.s.mode, self.lang_now).to_string();
        let px = (11.0 * self.scale).round() as i32;
        if self.badge.as_ref().is_none_or(|(t, p, _)| *t != text || *p != px) {
            let m = unsafe { text_mask(&text, px) };
            self.badge = Some((text, px, m));
        }
        let look = Look { face: self.face(), level: self.level, spin: self.spin, wave: self.wave.iter().copied().collect() };
        let n = self.n();
        let pixels = draw::render(n, self.scale, &look, self.badge.as_ref().map(|b| &b.2));
        unsafe { update_layered(self.bubble, n, &pixels) };
    }

    fn set_timer(&mut self, on: bool) {
        if on && !self.timer_on {
            unsafe { SetTimer(self.main, TICK, 33, None) };
        } else if !on && self.timer_on {
            unsafe { KillTimer(self.main, TICK) };
        }
        self.timer_on = on;
    }

    fn tray(&self, msg: u32) {
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.main;
            nid.uID = 1;
            nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY;
            nid.hIcon = self.icon;
            let tip = if self.hotkey_ok { "BoloType \u{2014} bolo aur likho (Ctrl+Alt+Space)" } else { "BoloType \u{2014} bolo aur likho" };
            copy_w(&mut nid.szTip, tip);
            Shell_NotifyIconW(msg, &nid);
        }
    }

    fn notify(&self, title: &str, text: &str) {
        log(&format!("notify: {title}: {text}"));
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.main;
            nid.uID = 1;
            nid.uFlags = NIF_INFO;
            copy_w(&mut nid.szInfoTitle, title);
            copy_w(&mut nid.szInfo, text);
            nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn toggle(&mut self) {
        match self.st {
            St::Recording => self.stop(),
            St::Finishing => {}
            St::Idle => self.start(),
        }
    }

    fn start(&mut self) {
        self.start_into(null_mut());
    }

    /// Starts a dictation into `want` (a window the focus is being given back to), or into the window in front.
    fn start_into(&mut self, want: HWND) {
        if let Some(e) = &self.load_failed {
            self.notify("BoloType", &format!("Model load nahi hua: {e}"));
            return;
        }
        let front = keys::raw_front();
        let raw = if !want.is_null() && unsafe { IsWindow(want) } != 0 && keys::root(front) != keys::root(want) { want } else { front };
        let t = keys::root(raw);
        if !keys::can_type_into(t) {
            self.notify("Pehle jahan likhna hai wahan click karo", "Notepad, Word, browser... jahan cursor ho wahan click karke phir bubble dabao.");
            return;
        }
        if keys::elevated_above_us(t) {
            self.notify("Is app mein likh nahi sakta", "Ye app administrator (admin) ke roop mein chal raha hai, Windows typing nahi karne deta. BoloType ko bhi \"Run as administrator\" se kholo.");
            return;
        }
        self.id += 1;
        let id = self.id;
        self.target = t;
        self.target_raw = raw;
        // The focus is known once the app is in front (at once, unless it is still being given back).
        self.target_focus = if raw == front { keys::focus_now() } else { null_mut() };
        self.ended = false;
        self.typed.clear();
        self.want.clear();
        self.lead = None;
        let evtx = self.evtx.clone();
        let main = self.main as isize;
        let mic = audio::open(id, self.tx.clone(), self.wav.as_deref(), move |e| {
            let _ = evtx.send(Ev::MicError(id, e));
            unsafe { PostMessageW(main as HWND, WM_ENGINE, 0, 0) };
        });
        match mic {
            Ok(m) => self.mic = Some(m),
            Err(e) => {
                self.notify("Mic nahi khula", &e);
                return;
            }
        }
        log(&format!("start {id} into {}", keys::class_name(t)));
        let online = (self.s.use_online && !self.s.online_key.is_empty()).then(|| crate::online::Online::groq(&self.s.online_key));
        let _ = self.tx.send(Cmd::Start { id, mode: self.s.mode, fallback: self.s.last_auto, online });
        self.lang_now = match self.s.mode {
            Mode::Hindi => "hi",
            Mode::English => "en",
            Mode::Auto => self.s.last_auto,
        };
        self.st = St::Recording;
        self.level = 0.0;
        self.wave.iter_mut().for_each(|v| *v = 0.0);
        self.set_timer(true);
        self.redraw();
    }

    /// Stop listening; the last words are still typed.
    fn stop(&mut self) {
        self.mic = None;
        let _ = self.tx.send(Cmd::Stop { id: self.id });
        self.st = St::Finishing;
        self.since = Instant::now();
        self.redraw();
    }

    fn done(&mut self) {
        self.mic = None;
        self.st = St::Idle;
        let field = (self.target, self.target_focus);
        self.last_char = match self.typed.chars().last() {
            Some(c) => Some(c),
            None if self.last_field == field => self.last_char,
            None => None,
        };
        self.last_field = field;
        self.level = 0.0;
        self.redraw();
    }

    /// The app being typed into went away: drop the dictation; what was typed stays.
    fn pause(&mut self, why: &str) {
        if self.st == St::Idle {
            return;
        }
        log(&format!("pause {}: {why}", self.id));
        self.mic = None;
        let _ = self.tx.send(Cmd::Cancel { id: self.id });
        self.done();
        self.notify("Ruk gaya", why);
    }

    /// Whether the field being typed into is still in front: Some(true) yes, Some(false) it went away, None not
    /// known right now (switching windows, the menu or the taskbar is open).
    fn target_here(&mut self) -> Option<bool> {
        if self.in_menu {
            return None;
        }
        if keys::minimized(self.target) {
            return Some(false);
        }
        let raw = keys::raw_front();
        if raw.is_null() {
            return None;
        }
        if raw == self.target_raw {
            let f = keys::focus_now();
            if f.is_null() {
                return None;
            }
            if self.target_focus.is_null() {
                self.target_focus = f;
            }
            return Some(f == self.target_focus);
        }
        let r = keys::root(raw);
        if keys::is_shell(raw) || r == self.main || r == self.bubble {
            return None;
        }
        Some(false)
    }

    fn flush(&mut self) {
        if self.st == St::Idle || self.want == self.typed {
            return;
        }
        match self.target_here() {
            None => return,
            Some(false) => {
                self.pause("App badal gaya ya minimize hua \u{2014} wapas aakar cursor lagao aur bubble dabao.");
                return;
            }
            Some(true) => {}
        }
        if keys::modifiers_down() {
            return; // the tick tries again
        }
        let (erase, ins) = typer::diff(&self.typed, &self.want);
        if keys::send(erase, &ins) {
            self.typed = self.want.clone();
        } else {
            self.pause("Is app mein Windows typing nahi karne de raha (shayad ye admin app hai).");
        }
    }

    fn on_text(&mut self, text: String) {
        if self.st == St::Idle {
            return;
        }
        if self.lead.is_none() && !text.is_empty() {
            let same = self.last_field == (self.target, self.target_focus);
            self.lead = Some(typer::lead_space(if same { self.last_char } else { None }, &text));
        }
        self.want = if self.lead == Some(true) && !text.is_empty() { format!(" {text}") } else { text };
        self.flush();
    }

    fn drain(&mut self) {
        while let Ok(ev) = self.evrx.try_recv() {
            match ev {
                Ev::MicError(id, e) => {
                    if id == self.id && self.st == St::Recording {
                        self.notify("Mic", &e);
                        self.stop();
                    }
                }
                Ev::Engine(o) => self.on_engine(o),
            }
        }
    }

    fn on_engine(&mut self, o: Out) {
        match o {
            Out::Loaded => {
                log("models loaded");
                self.loaded = true;
                if !self.s.welcomed {
                    self.s.welcomed = true;
                    self.s.save();
                    self.notify("BoloType taiyaar hai", "Jahan likhna hai wahan click karo, phir bubble dabao (ya Ctrl+Alt+Space) aur bolo.");
                }
                self.redraw();
            }
            Out::LoadFailed(e) => {
                log(&format!("load failed: {e}"));
                self.load_failed = Some(e.clone());
                self.notify("Model load nahi hua", &e);
                self.redraw();
            }
            Out::Text { id, text } if id == self.id => self.on_text(text),
            Out::Lang { id, lang } if id == self.id => {
                self.lang_now = lang;
                self.redraw();
            }
            Out::Level { id, level } if id == self.id => {
                let v = (level * 12.0).sqrt().min(1.0);
                self.level = self.level.max(v);
                self.peak = self.peak.max(v);
            }
            Out::AutoLang(l) => {
                if self.s.last_auto != l {
                    self.s.last_auto = l;
                    self.s.save();
                }
            }
            Out::Error { id, message } if id == self.id => {
                log(&format!("error: {message}"));
                self.notify("BoloType", &message);
            }
            Out::OnlineError { id, message } if id == self.id => {
                log(&format!("online: {message}"));
                self.notify("Online engine nahi chala \u{2014} offline se likh raha hoon", &message);
            }
            Out::Silent { id } if id == self.id => {
                self.notify("Mic se awaaz nahi aa rahi", "Settings > Privacy > Microphone mein \"Let desktop apps access your microphone\" ON karo, ya sahi mic chuno.");
            }
            Out::IdleOff { id } if id == self.id => {
                self.notify("Mic band", "5 minute kuch nahi bola, isliye mic band kar diya. Phir bolna ho toh bubble dabao.");
            }
            Out::Ended { id } if id == self.id => {
                if self.st != St::Idle {
                    self.ended = true;
                    self.flush();
                    if self.typed == self.want {
                        self.done();
                    }
                }
            }
            _ => {}
        }
    }

    /// Every 250 ms: remembers the last app in front that can be typed into.
    fn watch(&mut self) {
        let t = keys::front();
        if keys::can_type_into(t) {
            self.last_app = keys::raw_front();
        }
    }

    fn tick(&mut self) {
        self.drain();
        self.spin = (self.spin + 0.22) % std::f32::consts::TAU;
        self.level *= 0.86;
        // The waveform moves one bar every ~100 ms.
        self.wave_t += 1;
        if self.wave_t % 3 == 0 {
            self.wave.pop_front();
            self.wave.push_back(self.peak);
            self.peak = 0.0;
        }
        if self.st != St::Idle {
            if self.target_here() == Some(false) {
                self.pause("App badal gaya ya minimize hua \u{2014} wapas aakar cursor lagao aur bubble dabao.");
            } else {
                self.flush();
            }
        }
        if self.st == St::Finishing {
            if self.ended && self.typed == self.want {
                self.done();
            } else if self.since.elapsed().as_secs() >= 20 {
                let _ = self.tx.send(Cmd::Cancel { id: self.id });
                self.done();
            }
        }
        self.redraw();
        let busy = self.st != St::Idle || (!self.loaded && self.load_failed.is_none());
        if !busy {
            self.set_timer(false);
        }
    }

    fn show_bubble(&mut self, show: bool) {
        self.s.hidden = !show;
        self.s.save();
        unsafe { ShowWindow(self.bubble, if show { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
        if show {
            self.redraw();
        }
    }

    fn set_mode(&mut self, m: Mode) {
        self.s.mode = m;
        self.s.save();
        self.lang_now = match m {
            Mode::Hindi => "hi",
            Mode::English => "en",
            Mode::Auto => self.s.last_auto,
        };
        self.redraw();
    }

    fn menu(&self) -> HMENU {
        unsafe {
            let m = CreatePopupMenu();
            let item = |flags: u32, id: usize, text: &str| {
                AppendMenuW(m, flags, id, w(text).as_ptr());
            };
            let rec = self.st != St::Idle;
            item(MF_STRING, 1, if rec { "Bolna band karo\tCtrl+Alt+Space" } else { "Bolna shuru karo\tCtrl+Alt+Space" });
            item(MF_SEPARATOR, 0, "");
            let chk = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
            item(MF_STRING | chk(self.s.mode == Mode::Hindi), 10, "हिंदी (Hindi)");
            item(MF_STRING | chk(self.s.mode == Mode::English), 11, "English");
            item(MF_STRING | chk(self.s.mode == Mode::Auto), 12, "Auto (हिंदी / English)");
            item(MF_SEPARATOR, 0, "");
            let has_key = !self.s.online_key.is_empty();
            item(MF_STRING | chk(self.s.use_online && has_key), 30, "Online engine (Whisper) \u{2014} internet ho toh behtar likhe");
            item(MF_STRING, 31, if has_key { "Online key badlo (copy karke yahan dabao)" } else { "Online key daalo (copy karke yahan dabao)" });
            item(MF_STRING, 32, "Free online key kaise le?");
            item(MF_SEPARATOR, 0, "");
            item(MF_STRING, 20, if self.s.hidden { "Bubble dikhao" } else { "Bubble chhupao" });
            item(MF_STRING | chk(startup_on()), 21, "Windows ke saath chalu karo");
            item(MF_STRING, 22, "Mic settings kholo");
            item(MF_STRING, 23, "Kaise use karein?");
            item(MF_SEPARATOR, 0, "");
            item(MF_STRING, 99, "BoloType band karo");
            m
        }
    }
}

/// Shows the menu at the cursor and runs the chosen item.
fn popup_menu() {
    let Some((m, main, prev)) = with(|a| {
        a.in_menu = true;
        let prev = if a.st != St::Idle { a.target_raw } else { a.last_app };
        (a.menu(), a.main, prev)
    }) else {
        return;
    };
    let cmd = unsafe {
        SetForegroundWindow(main);
        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, main, null());
        PostMessageW(main, WM_NULL, 0, 0);
        DestroyMenu(m);
        // Give the focus back to the app being typed into (we may: we are in front now).
        if !prev.is_null() && IsWindow(prev) != 0 && IsIconic(prev) == 0 {
            SetForegroundWindow(prev);
        }
        c
    };
    with(|a| a.in_menu = false);
    match cmd {
        1 => {
            // Start into the app the menu was opened over: giving it the focus back may take a moment.
            with(|a| if a.st == St::Idle { a.start_into(prev) } else { a.toggle() });
        }
        10 => {
            with(|a| a.set_mode(Mode::Hindi));
        }
        11 => {
            with(|a| a.set_mode(Mode::English));
        }
        12 => {
            with(|a| a.set_mode(Mode::Auto));
        }
        20 => {
            with(|a| {
                let h = a.s.hidden;
                a.show_bubble(h)
            });
        }
        21 => set_startup(!startup_on()),
        30 => {
            with(|a| {
                if a.s.online_key.is_empty() {
                    a.notify("Pehle online key daalo", "Groq ki free key copy karo, phir menu mein \"Online key daalo\" dabao.");
                } else {
                    a.s.use_online = !a.s.use_online;
                    a.s.save();
                    a.notify("Online engine", if a.s.use_online { "ON: internet hoga toh Whisper se behtar likhega, nahi toh offline." } else { "OFF: sirf offline engine." });
                }
            });
        }
        31 => {
            let key = clipboard_text().unwrap_or_default();
            let key = key.trim().to_string();
            with(|a| {
                if key.len() >= 20 && !key.contains(char::is_whitespace) {
                    a.s.online_key = key;
                    a.s.use_online = true;
                    a.s.save();
                    a.notify("Online key save ho gayi", "Online engine ON hai. Internet hoga toh har sentence Whisper se behtar likha jaayega.");
                } else {
                    a.notify("Clipboard mein key nahi mili", "console.groq.com/keys se key banao, use copy karo (Ctrl+C), phir ye option dabao.");
                }
            });
        }
        32 => unsafe {
            MessageBoxW(null_mut(), w(ONLINE_HELP).as_ptr(), w("BoloType \u{2014} online engine").as_ptr(), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
            ShellExecuteW(null_mut(), w("open").as_ptr(), w("https://console.groq.com/keys").as_ptr(), null(), null(), SW_SHOWNORMAL);
        },
        22 => unsafe {
            ShellExecuteW(null_mut(), w("open").as_ptr(), w("ms-settings:privacy-microphone").as_ptr(), null(), null(), SW_SHOWNORMAL);
        },
        23 => unsafe {
            MessageBoxW(null_mut(), w(HELP).as_ptr(), w("BoloType").as_ptr(), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
        },
        99 => unsafe {
            DestroyWindow(main);
        },
        _ => {}
    }
}

static mut TASKBAR_CREATED: u32 = 0;
static BUBBLE: std::sync::atomic::AtomicPtr<core::ffi::c_void> = std::sync::atomic::AtomicPtr::new(null_mut());
const WATCH: usize = 2;

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let is_bubble = h == BUBBLE.load(std::sync::atomic::Ordering::Relaxed);
    match msg {
        WM_ENGINE => {
            with(|a| a.drain());
            return 0;
        }
        WM_TIMER => {
            if wp == WATCH {
                with(|a| a.watch());
            } else {
                with(|a| a.tick());
            }
            return 0;
        }
        WM_CAPTURECHANGED if is_bubble => {
            with(|a| a.drag = None);
            return 0;
        }
        WM_HOTKEY => {
            with(|a| a.toggle());
            return 0;
        }
        WM_TRAY => {
            let m = (lp as u32) & 0xFFFF;
            if m == WM_RBUTTONUP || m == WM_LBUTTONUP {
                popup_menu();
            }
            return 0;
        }
        WM_SHOW => {
            with(|a| a.show_bubble(true));
            return 0;
        }
        WM_MOUSEACTIVATE if is_bubble => return MA_NOACTIVATE as LRESULT,
        WM_SETCURSOR if is_bubble => {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            return 1;
        }
        WM_LBUTTONDOWN if is_bubble => {
            let mut pt: POINT = std::mem::zeroed();
            GetCursorPos(&mut pt);
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            with(|a| a.drag = Some(Drag { sx: pt.x, sy: pt.y, wx: r.left, wy: r.top, moved: false }));
            SetCapture(h);
            return 0;
        }
        WM_MOUSEMOVE if is_bubble => {
            let mut pt: POINT = std::mem::zeroed();
            GetCursorPos(&mut pt);
            let pos = with(|a| {
                let d = a.drag.as_mut()?;
                let (dx, dy) = (pt.x - d.sx, pt.y - d.sy);
                if !d.moved && dx.abs() + dy.abs() > (6.0 * a.scale) as i32 {
                    d.moved = true;
                }
                d.moved.then_some((d.wx + dx, d.wy + dy))
            })
            .flatten();
            if let Some((x, y)) = pos {
                SetWindowPos(h, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            return 0;
        }
        WM_LBUTTONUP if is_bubble => {
            // Take the drag first: ReleaseCapture sends WM_CAPTURECHANGED, which clears it.
            let drag = with(|a| a.drag.take()).flatten();
            ReleaseCapture();
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            with(|a| {
                let Some(d) = drag else { return };
                if d.moved {
                    // Keep it on the screen it was dropped on.
                    let n = a.n() as i32;
                    let (mut x, mut y) = (r.left, r.top);
                    if let Some(wa) = work_area_at(x + n / 2, y + n / 2) {
                        x = x.clamp(wa.left, wa.right - n);
                        y = y.clamp(wa.top, wa.bottom - n);
                        SetWindowPos(h, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    a.s.pos = Some((x, y));
                    a.s.save();
                } else {
                    a.toggle();
                }
            });
            return 0;
        }
        WM_RBUTTONUP if is_bubble => {
            popup_menu();
            return 0;
        }
        WM_DPICHANGED if is_bubble => {
            let dpi = ((wp >> 16) & 0xFFFF) as f32;
            with(|a| {
                a.scale = (dpi / 96.0).max(1.0);
                a.redraw();
            });
            return 0;
        }
        WM_DESTROY if !is_bubble => {
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }
    if TASKBAR_CREATED != 0 && msg == TASKBAR_CREATED {
        with(|a| a.tray(NIM_ADD));
        return 0;
    }
    DefWindowProcW(h, msg, wp, lp)
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let wav = args.iter().position(|a| a == "--wav").and_then(|i| args.get(i + 1)).cloned();
    unsafe {
        let _mutex = CreateMutexW(null(), 0, w("Local\\BoloType.SingleInstance").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let other = FindWindowW(w(MAIN_CLASS).as_ptr(), null());
            if !other.is_null() {
                PostMessageW(other, WM_SHOW, 0, 0);
            }
            return;
        }
        log("start");
        TASKBAR_CREATED = RegisterWindowMessageW(w("TaskbarCreated").as_ptr());
        let hinst = GetModuleHandleW(null());
        let icon = make_icon(GetSystemMetrics(SM_CXSMICON).max(16) as usize);
        let big = make_icon(GetSystemMetrics(SM_CXICON).max(32) as usize);
        for (name, cursor) in [(MAIN_CLASS, IDC_ARROW), (BUBBLE_CLASS, IDC_HAND)] {
            let cn = w(name);
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: big,
                hCursor: LoadCursorW(null_mut(), cursor),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: cn.as_ptr(),
                hIconSm: icon,
            };
            RegisterClassExW(&wc);
            std::mem::forget(cn);
        }
        let main = CreateWindowExW(0, w(MAIN_CLASS).as_ptr(), w("BoloType").as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null());
        let s = Settings::load();
        let pa = primary_work_area();
        let n0 = draw::size(1.0) as i32;
        let (mut x, mut y) = s.pos.unwrap_or((pa.right - n0 - 12, pa.top + (pa.bottom - pa.top) * 55 / 100));
        if work_area_at(x + n0 / 2, y + n0 / 2).is_none() {
            (x, y) = (pa.right - n0 - 12, pa.top + (pa.bottom - pa.top) * 55 / 100);
        }
        let bubble = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w(BUBBLE_CLASS).as_ptr(),
            w("BoloType bubble").as_ptr(),
            WS_POPUP,
            x,
            y,
            n0,
            n0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        BUBBLE.store(bubble, std::sync::atomic::Ordering::Relaxed);
        let dpi = GetDpiForWindow(bubble);
        let scale = if dpi == 0 { 1.0 } else { (dpi as f32 / 96.0).max(1.0) };
        // Place it again at its real size, inside the screen.
        let n = draw::size(scale) as i32;
        if let Some(wa) = work_area_at(x + n0 / 2, y + n0 / 2) {
            if s.pos.is_none() {
                x = wa.right - n - 12;
            }
            x = x.clamp(wa.left, (wa.right - n).max(wa.left));
            y = y.clamp(wa.top, (wa.bottom - n).max(wa.top));
        }
        SetWindowPos(bubble, null_mut(), x, y, n, n, SWP_NOZORDER | SWP_NOACTIVATE);

        let (tx, rx) = channel::<Cmd>();
        let me = tx.clone();
        let (evtx, evrx) = channel::<Ev>();
        let etx = evtx.clone();
        let mainv = main as isize;
        std::thread::Builder::new()
            .name("bolo-asr".into())
            .spawn(move || {
                engine::run(rx, me, move |o| {
                    let _ = etx.send(Ev::Engine(o));
                    PostMessageW(mainv as HWND, WM_ENGINE, 0, 0);
                })
            })
            .expect("engine thread");

        let hotkey_ok = RegisterHotKey(main, HOTKEY, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_SPACE as u32) != 0;
        if !hotkey_ok {
            log("hotkey Ctrl+Alt+Space is taken");
        }
        let lang_now = match s.mode {
            Mode::Hindi => "hi",
            Mode::English => "en",
            Mode::Auto => s.last_auto,
        };
        let hidden = s.hidden;
        let app = App {
            main,
            bubble,
            icon,
            tx: tx.clone(),
            evtx,
            evrx,
            s,
            wav,
            loaded: false,
            load_failed: None,
            st: St::Idle,
            id: 0,
            mic: None,
            target: null_mut(),
            target_raw: null_mut(),
            target_focus: null_mut(),
            last_app: null_mut(),
            in_menu: false,
            ended: false,
            typed: String::new(),
            want: String::new(),
            lead: None,
            last_field: (null_mut(), null_mut()),
            last_char: None,
            lang_now,
            level: 0.0,
            peak: 0.0,
            wave: std::iter::repeat_n(0.0, 7).collect(),
            wave_t: 0,
            spin: 0.0,
            since: Instant::now(),
            scale,
            badge: None,
            drag: None,
            timer_on: false,
            hotkey_ok,
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with(|a| {
            a.tray(NIM_ADD);
            a.redraw();
            a.set_timer(true);
            SetTimer(a.main, WATCH, 250, None);
            fix_startup_path();
            if !hidden {
                ShowWindow(a.bubble, SW_SHOWNOACTIVATE);
            }
        });

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        with(|a| {
            a.mic = None;
            a.tray(NIM_DELETE);
        });
        let _ = tx.send(Cmd::Quit);
        log("exit");
    }
}
