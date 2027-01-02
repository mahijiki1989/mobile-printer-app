//! The Windows app: a floating bubble over all windows and a tray icon. Click the bubble (or Ctrl+Alt+Space) and
//! speak: the words are typed where the cursor is, in whatever app is in front. If that app is minimized or another
//! one comes to the front, typing stops; what was typed stays.

mod audio;
mod draw;
mod keys;

use crate::engine::{self, Cmd, Mode, Out};
use crate::online::{Online, Provider};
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
\u{2022} Bolte-bolte band karna ho toh bolo: \"रुक जाओ\" ya \"stop\" (thoda ruk ke). Ye shabd likhe nahi jaate.\n\
\u{2022} Word mein Kruti Dev 010 font hai? Right-click > Hindi font > Kruti Dev 010 chuno. Mangal/Kokila ke liye Unicode.\n\
\u{2022} Engine: Offline (bina internet), Online (Groq ya Gemini, free key se), ya Dono.\n\
\u{2022} Admin wale apps (jaise Task Manager) mein Windows typing nahi karne deta.\n\
\u{2022} Mic se awaaz na aaye: Settings > Privacy > Microphone mein \"desktop apps\" ko allow karo.";

fn key_help(p: Provider) -> &'static str {
    match p {
        Provider::Groq => "Groq (Whisper Large-v3) ki free key:\n\n\
1. \"Key kaise le?\" dabao: browser mein console.groq.com/keys khulega.\n\
2. Google ya email se free account banao (Sign up / Log in).\n\
3. \"Create API Key\" dabao, koi bhi naam do, key copy karo (Copy button ya Ctrl+C).\n\
4. Yahan box mein Ctrl+V karo (ya \"Paste karo\" dabao), phir Save.\n\n\
Key \"gsk_\" se shuru hoti hai. Free limit poori ho jaaye toh kuch der baad phir chalti hai.",
        Provider::Gemini => "Google Gemini ki free key:\n\n\
1. \"Key kaise le?\" dabao: browser mein aistudio.google.com/apikey khulega.\n\
2. Google account se login karo.\n\
3. \"Create API key\" dabao, key copy karo.\n\
4. Yahan box mein Ctrl+V karo (ya \"Paste karo\" dabao), phir Save.\n\n\
Key \"AIza\" se shuru hoti hai. Free limit har din milti hai.",
    }
}

fn key_url(p: Provider) -> &'static str {
    match p {
        Provider::Groq => "https://console.groq.com/keys",
        Provider::Gemini => "https://aistudio.google.com/apikey",
    }
}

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
    engine: EngineMode,
    provider: Provider,
    groq_key: String,
    gemini_key: String,
    /// Hindi written in the Kruti Dev 010 font encoding instead of Unicode.
    kruti: bool,
    typing: TypeMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EngineMode {
    /// TinyASR only, no internet.
    Offline,
    /// The online engine only (the offline words if it fails).
    Online,
    /// Offline words at once, corrected by the online engine.
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TypeMode {
    /// Paste, except in Word (keys there).
    Auto,
    Paste,
    Keys,
}

impl Settings {
    fn path() -> std::path::PathBuf {
        data_dir().join("settings.ini")
    }

    fn load() -> Settings {
        let mut s = Settings {
            mode: Mode::Auto,
            last_auto: "hi",
            pos: None,
            hidden: false,
            welcomed: false,
            engine: EngineMode::Offline,
            provider: Provider::Groq,
            groq_key: String::new(),
            gemini_key: String::new(),
            kruti: false,
            typing: TypeMode::Auto,
        };
        let text = std::fs::read_to_string(Self::path()).unwrap_or_default();
        let (mut x, mut y) = (None, None);
        // Settings from before this version (no "engine=" line): Auto language, which writes Hindi and English each
        // in its own script, becomes the choice.
        let old = !text.is_empty() && !text.lines().any(|l| l.trim_start().starts_with("engine="));
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "mode" => s.mode = if old { Mode::Auto } else { Mode::from_key(v.trim()) },
                "last_auto" => s.last_auto = if v.trim() == "en" { "en" } else { "hi" },
                "x" => x = v.trim().parse().ok(),
                "y" => y = v.trim().parse().ok(),
                "hidden" => s.hidden = v.trim() == "1",
                "welcomed" => s.welcomed = v.trim() == "1",
                // Older versions: one Groq key and an on/off switch.
                "online_key" | "groq_key" => s.groq_key = v.trim().to_string(),
                "use_online" => {
                    if v.trim() == "1" {
                        s.engine = EngineMode::Both
                    }
                }
                "gemini_key" => s.gemini_key = v.trim().to_string(),
                "engine" => {
                    s.engine = match v.trim() {
                        "online" => EngineMode::Online,
                        "both" => EngineMode::Both,
                        _ => EngineMode::Offline,
                    }
                }
                "provider" => s.provider = if v.trim() == "gemini" { Provider::Gemini } else { Provider::Groq },
                "font" => s.kruti = v.trim() == "krutidev",
                "typing" => {
                    s.typing = match v.trim() {
                        "paste" => TypeMode::Paste,
                        "keys" => TypeMode::Keys,
                        _ => TypeMode::Auto,
                    }
                }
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
            "mode={}\nlast_auto={}\nhidden={}\nwelcomed={}\nengine={}\nprovider={}\ngroq_key={}\ngemini_key={}\nfont={}\ntyping={}\n",
            self.mode.key(),
            self.last_auto,
            self.hidden as u8,
            self.welcomed as u8,
            match self.engine {
                EngineMode::Offline => "offline",
                EngineMode::Online => "online",
                EngineMode::Both => "both",
            },
            if self.provider == Provider::Gemini { "gemini" } else { "groq" },
            self.groq_key,
            self.gemini_key,
            if self.kruti { "krutidev" } else { "unicode" },
            match self.typing {
                TypeMode::Auto => "auto",
                TypeMode::Paste => "paste",
                TypeMode::Keys => "keys",
            },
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
    /// This dictation types by pasting (Ctrl+V) instead of keys.
    use_paste: bool,
    /// The user's clipboard while we paste through it, and when to put it back.
    clip_saved: Option<keys::clip::Saved>,
    clip_back_at: Option<Instant>,
    /// A paste the app has not yet taken the text of: when, and what had been typed before it.
    paste_wait: Option<(Instant, String)>,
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
        self.since = Instant::now();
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
        let online = match (self.s.engine, self.s.provider) {
            (EngineMode::Offline, _) => None,
            (_, Provider::Groq) if !self.s.groq_key.is_empty() => Some(Online::groq(&self.s.groq_key)),
            (_, Provider::Gemini) if !self.s.gemini_key.is_empty() => Some(Online::gemini(&self.s.gemini_key)),
            _ => {
                self.notify("Online key nahi hai \u{2014} offline se likh raha hoon", "Right-click > Engine > key daalo.");
                None
            }
        };
        let offline_text = self.s.engine != EngineMode::Online;
        self.use_paste = match self.s.typing {
            TypeMode::Paste => true,
            TypeMode::Keys => false,
            // Word takes typed Unicode well and shows a paste button after each paste.
            // Spreadsheets: a paste into a cell not being edited replaces it.
            TypeMode::Auto => !matches!(keys::class_name(t).as_str(), "OpusApp" | "XLMAIN" | "rctrl_renwnd32" | "SALFRAME" | "PPTFrameClass" | "screenClass"),
        };
        let _ = self.tx.send(Cmd::Start { id, mode: self.s.mode, fallback: self.s.last_auto, online, offline_text });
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
        if self.clip_saved.is_some() {
            self.clip_back_at = Some(Instant::now());
        }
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
        // The app must take the pasted text before the clipboard changes again.
        if !self.paste_settled() {
            return; // the tick tries again
        }
        let (erase, ins) = typer::diff(&self.typed, &self.want);
        if !self.use_paste || ins.is_empty() {
            if keys::send(erase, &ins) {
                self.typed = self.want.clone();
            } else {
                self.pause("Is app mein Windows typing nahi karne de raha (shayad ye admin app hai).");
            }
            return;
        }
        // The user copied something during the dictation: that is what to put back at the end.
        if self.clip_saved.is_some() && keys::clip::changed_by_user() {
            self.clip_saved = None;
        }
        if self.clip_saved.is_none() {
            match keys::clip::save(self.main) {
                Some(c) => self.clip_saved = Some(c),
                None => {
                    // The clipboard is held by another program: type this piece instead.
                    if keys::send(erase, &ins) {
                        self.typed = self.want.clone();
                    }
                    return;
                }
            }
        }
        self.clip_back_at = None;
        if !keys::clip::set_text(self.main, &ins) {
            // The clipboard is busy: type this piece instead.
            if keys::send(erase, &ins) {
                self.typed = self.want.clone();
            }
            return;
        }
        let before = self.typed.clone();
        if keys::send(erase, "") && keys::send_paste() {
            self.typed = self.want.clone();
            self.paste_wait = Some((Instant::now(), before));
        } else {
            self.pause("Is app mein Windows typing nahi karne de raha (shayad ye admin app hai).");
        }
    }

    /// No paste is waiting for the app to take its text. A paste not taken in 1.5 s did not happen: that app gets
    /// keys instead.
    fn paste_settled(&mut self) -> bool {
        let Some((at, before)) = &self.paste_wait else { return true };
        if keys::clip::taken() {
            self.paste_wait = None;
            return true;
        }
        if at.elapsed().as_millis() < 1500 {
            return false;
        }
        log("paste not taken: typing keys");
        if self.st != St::Idle {
            self.typed = before.clone();
            self.use_paste = false;
        }
        self.paste_wait = None;
        true
    }

    fn on_text(&mut self, text: String) {
        if self.st == St::Idle {
            return;
        }
        let text = if self.s.kruti && text.chars().any(|c| ('\u{0900}'..='\u{097F}').contains(&c)) {
            crate::krutidev::to_krutidev(&text)
        } else {
            text
        };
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
                if self.st == St::Recording {
                    self.mic = None;
                    self.st = St::Finishing;
                    self.since = Instant::now();
                }
                self.notify("Mic band", "5 minute kuch nahi bola, isliye mic band kar diya. Phir bolna ho toh bubble dabao.");
            }
            Out::VoiceStop { id } if id == self.id => {
                if self.st == St::Recording {
                    log("voice stop");
                    self.mic = None;
                    self.st = St::Finishing;
                    self.since = Instant::now();
                    self.redraw();
                }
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
        if self.st != St::Idle && self.ended && self.typed == self.want {
            self.done();
        } else if self.st == St::Finishing {
            if self.since.elapsed().as_secs() >= 20 {
                let _ = self.tx.send(Cmd::Cancel { id: self.id });
                self.done();
            }
        }
        if self.st == St::Idle {
            self.paste_settled();
        }
        if self.paste_wait.is_none() && self.clip_back_at.is_some_and(|t| t.elapsed().as_millis() >= 500) {
            self.restore_clipboard();
        }
        self.redraw();
        let busy = self.st != St::Idle || (!self.loaded && self.load_failed.is_none()) || self.clip_back_at.is_some();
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
            let chk = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
            let add = |m: HMENU, flags: u32, id: usize, text: &str| {
                AppendMenuW(m, flags, id, w(text).as_ptr());
            };
            let sub = |m: HMENU, items: &[(u32, usize, &str)], title: &str| {
                let p = CreatePopupMenu();
                for &(f, id, t) in items {
                    add(p, f, id, t);
                }
                AppendMenuW(m, MF_POPUP, p as usize, w(title).as_ptr());
            };
            let m = CreatePopupMenu();
            let rec = self.st != St::Idle;
            add(m, MF_STRING, 1, if rec { "Bolna band karo\tCtrl+Alt+Space" } else { "Bolna shuru karo\tCtrl+Alt+Space" });
            add(m, MF_SEPARATOR, 0, "");
            let lang = match self.s.mode {
                Mode::Hindi => "हिंदी",
                Mode::English => "English",
                Mode::Auto => "Auto",
            };
            sub(
                m,
                &[
                    (MF_STRING | chk(self.s.mode == Mode::Hindi), 10, "हिंदी (Hindi)"),
                    (MF_STRING | chk(self.s.mode == Mode::English), 11, "English"),
                    (MF_STRING | chk(self.s.mode == Mode::Auto), 12, "Auto (हिंदी / English)"),
                ],
                &format!("Bhasha: {lang}"),
            );
            let prov = if self.s.provider == Provider::Gemini { "Gemini" } else { "Groq" };
            let eng = match self.s.engine {
                EngineMode::Offline => "Offline".to_string(),
                EngineMode::Online => format!("Online ({prov})"),
                EngineMode::Both => format!("Dono (Offline + {prov})"),
            };
            let gk = if self.s.groq_key.is_empty() { "Groq key daalo..." } else { "Groq key badlo... (key hai \u{2713})" };
            let mk = if self.s.gemini_key.is_empty() { "Gemini key daalo..." } else { "Gemini key badlo... (key hai \u{2713})" };
            sub(
                m,
                &[
                    (MF_STRING | chk(self.s.engine == EngineMode::Offline), 40, "Offline (Telegram TinyASR) \u{2014} bina internet"),
                    (MF_STRING | chk(self.s.engine == EngineMode::Online), 41, "Online \u{2014} sirf internet wala engine"),
                    (MF_STRING | chk(self.s.engine == EngineMode::Both), 42, "Dono \u{2014} offline turant, online sudhaar"),
                    (MF_SEPARATOR, 0, ""),
                    (MF_STRING | chk(self.s.provider == Provider::Groq), 43, "Online: Groq Whisper Large-v3 (free)"),
                    (MF_STRING | chk(self.s.provider == Provider::Gemini), 44, "Online: Google Gemini (free)"),
                    (MF_SEPARATOR, 0, ""),
                    (MF_STRING, 45, gk),
                    (MF_STRING, 46, mk),
                ],
                &format!("Engine: {eng}"),
            );
            sub(
                m,
                &[
                    (MF_STRING | chk(!self.s.kruti), 50, "Unicode (Mangal, Kokila, Nirmala, Arial...)"),
                    (MF_STRING | chk(self.s.kruti), 51, "Kruti Dev 010"),
                ],
                if self.s.kruti { "Hindi font: Kruti Dev 010" } else { "Hindi font: Unicode" },
            );
            sub(
                m,
                &[
                    (MF_STRING | chk(self.s.typing == TypeMode::Auto), 60, "Auto (sabse sahi)"),
                    (MF_STRING | chk(self.s.typing == TypeMode::Paste), 61, "Paste se"),
                    (MF_STRING | chk(self.s.typing == TypeMode::Keys), 62, "Keys se"),
                ],
                "Likhne ka tareeka",
            );
            add(m, MF_SEPARATOR, 0, "");
            add(m, MF_STRING, 20, if self.s.hidden { "Bubble dikhao" } else { "Bubble chhupao" });
            add(m, MF_STRING | chk(startup_on()), 21, "Windows ke saath chalu karo");
            add(m, MF_STRING, 22, "Mic settings kholo");
            add(m, MF_STRING, 23, "Kaise use karein?");
            add(m, MF_SEPARATOR, 0, "");
            add(m, MF_STRING, 99, "BoloType band karo");
            m
        }
    }

    /// Puts back the user's clipboard, unless they copied something since.
    fn restore_clipboard(&mut self) {
        self.clip_back_at = None;
        if let Some(c) = self.clip_saved.take() {
            if !keys::clip::changed_by_user() {
                keys::clip::restore(self.main, &c);
            }
        }
    }

    fn set_engine(&mut self, e: EngineMode) {
        let key_missing = match self.s.provider {
            Provider::Groq => self.s.groq_key.is_empty(),
            Provider::Gemini => self.s.gemini_key.is_empty(),
        };
        self.s.engine = e;
        self.s.save();
        if e != EngineMode::Offline && key_missing {
            self.notify("Online key daalo", "Right-click > Engine > key daalo. Tab tak offline se likhega.");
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
        40 => {
            with(|a| a.set_engine(EngineMode::Offline));
        }
        41 => {
            with(|a| a.set_engine(EngineMode::Online));
        }
        42 => {
            with(|a| a.set_engine(EngineMode::Both));
        }
        43 | 44 => {
            with(|a| {
                a.s.provider = if cmd == 44 { Provider::Gemini } else { Provider::Groq };
                let e = a.s.engine;
                a.set_engine(e);
            });
        }
        45 => key_dialog(Provider::Groq),
        46 => key_dialog(Provider::Gemini),
        50 | 51 => {
            with(|a| {
                a.s.kruti = cmd == 51;
                a.s.save();
                if a.s.kruti {
                    a.notify("Kruti Dev 010", "Ab Hindi Kruti Dev ke hisaab se likhegi. Word mein font Kruti Dev 010 chuna hona chahiye.");
                }
            });
        }
        60..=62 => {
            with(|a| {
                a.s.typing = match cmd {
                    61 => TypeMode::Paste,
                    62 => TypeMode::Keys,
                    _ => TypeMode::Auto,
                };
                a.s.save();
            });
        }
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
        WM_RENDERFORMAT => {
            keys::clip::render(wp as u32);
            return 0;
        }
        WM_RENDERALLFORMATS => {
            keys::clip::render_all(h);
            return 0;
        }
        WM_ENDSESSION if wp != 0 && !is_bubble => {
            with(|a| a.restore_clipboard());
            return 0;
        }
        WM_DESTROY if !is_bubble => {
            with(|a| a.restore_clipboard());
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
            use_paste: true,
            clip_saved: None,
            clip_back_at: None,
            paste_wait: None,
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

// ---------------------------------------------------------------- the key box

const KEY_CLASS: &str = "BoloTypeKey";
const ID_EDIT: usize = 201;
const ID_PASTE: usize = 202;
const ID_HOW: usize = 203;
const ID_SAVE: usize = 204;
const ID_CANCEL: usize = 205;
const ID_DEL: usize = 206;

thread_local! {
    static KEY_WIN: std::cell::Cell<HWND> = const { std::cell::Cell::new(null_mut()) };
    static KEY_BOX: RefCell<(Provider, HWND, Option<String>)> = const { RefCell::new((Provider::Groq, null_mut(), None)) };
}

fn edit_text(h: HWND) -> String {
    unsafe {
        let n = GetWindowTextLengthW(h);
        let mut b = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32);
        String::from_utf16_lossy(&b[..got.max(0) as usize])
    }
}

unsafe extern "system" fn key_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            // Enter and Esc come as IDOK and IDCANCEL.
            let id = match wp & 0xFFFF {
                1 => ID_SAVE,
                2 => ID_CANCEL,
                x => x,
            };
            let (p, edit) = KEY_BOX.with(|k| (k.borrow().0, k.borrow().1));
            match id {
                ID_PASTE => {
                    if let Some(t) = clipboard_text() {
                        SetWindowTextW(edit, w(t.trim()).as_ptr());
                    }
                    SetFocus(edit);
                }
                ID_HOW => {
                    ShellExecuteW(null_mut(), w("open").as_ptr(), w(key_url(p)).as_ptr(), null(), null(), SW_SHOWNORMAL);
                }
                ID_SAVE | ID_DEL => {
                    let key: String = if id == ID_DEL { String::new() } else { edit_text(edit).split_whitespace().collect() };
                    if id == ID_SAVE && key.len() < 20 {
                        MessageBoxW(h, w("Ye key poori nahi lag rahi. Poori key copy karke box mein Ctrl+V karo.").as_ptr(), w("BoloType").as_ptr(), MB_OK | MB_ICONWARNING);
                        return 0;
                    }
                    KEY_BOX.with(|k| k.borrow_mut().2 = Some(key));
                    DestroyWindow(h);
                }
                ID_CANCEL => {
                    DestroyWindow(h);
                }
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(h);
            0
        }
        WM_CTLCOLORSTATIC => GetStockObject(WHITE_BRUSH) as LRESULT,
        0x0400 /* DM_GETDEFID */ => (ID_SAVE | 0x534B << 16) as LRESULT,
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// A small window to paste and save an online key.
fn key_dialog(p: Provider) {
    let (main, old) = match with(|a| (a.main, if p == Provider::Groq { a.s.groq_key.clone() } else { a.s.gemini_key.clone() })) {
        Some(v) => v,
        None => return,
    };
    let name = if p == Provider::Groq { "Groq (Whisper)" } else { "Google Gemini" };
    // One box at a time.
    let open = KEY_WIN.with(|k| k.get());
    if !open.is_null() && unsafe { IsWindow(open) } != 0 {
        unsafe { SetForegroundWindow(open) };
        return;
    }
    unsafe {
        let hinst = GetModuleHandleW(null());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(key_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetStockObject(WHITE_BRUSH) as HBRUSH,
            lpszClassName: w(KEY_CLASS).leak().as_ptr(),
            hIcon: LoadIconW(hinst, 1 as _),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc); // fails harmlessly the second time
        let dpi = GetDpiForWindow(main).max(96) as i32;
        let s = |v: i32| v * dpi / 96;
        let (ww, wh) = (s(520), s(360));
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let dlg = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_DLGMODALFRAME,
            w(KEY_CLASS).as_ptr(),
            w(&format!("BoloType \u{2014} {name} key")).as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            (sw - ww) / 2,
            (sh - wh) / 2,
            ww,
            wh,
            main, // owned by the app: a dictation waits instead of stopping while the box is in front
            null_mut(),
            hinst,
            null(),
        );
        if dlg.is_null() {
            return;
        }
        KEY_WIN.with(|k| k.set(dlg));
        let font = CreateFontW(-s(15), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, w("Segoe UI").as_ptr());
        let ctl = |ex: u32, class: &str, text: &str, style: u32, x: i32, y: i32, cw: i32, ch: i32, id: usize| {
            let c = CreateWindowExW(ex, w(class).as_ptr(), w(text).as_ptr(), WS_CHILD | WS_VISIBLE | style, s(x), s(y), s(cw), s(ch), dlg, id as _, hinst, null());
            SendMessageW(c, WM_SETFONT, font as usize, 1);
            c
        };
        ctl(0, "STATIC", key_help(p), 0, 16, 10, 488, 190, 0);
        let edit = ctl(WS_EX_CLIENTEDGE, "EDIT", &old, WS_TABSTOP | ES_AUTOHSCROLL as u32, 16, 206, 488, 28, ID_EDIT);
        ctl(0, "BUTTON", "Paste karo", WS_TABSTOP, 16, 246, 110, 32, ID_PASTE);
        ctl(0, "BUTTON", "Key kaise le?", WS_TABSTOP, 134, 246, 120, 32, ID_HOW);
        if !old.is_empty() {
            ctl(0, "BUTTON", "Key hatao", WS_TABSTOP, 262, 246, 100, 32, ID_DEL);
        }
        ctl(0, "BUTTON", "Save", WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 404, 246, 100, 32, ID_SAVE);
        ctl(0, "BUTTON", "Cancel", WS_TABSTOP, 404, 284, 100, 28, ID_CANCEL);
        KEY_BOX.with(|k| *k.borrow_mut() = (p, edit, None));
        SetForegroundWindow(dlg);
        SetFocus(edit);
        SendMessageW(edit, 0x00B1 /* EM_SETSEL */, 0, -1);
        // Its own message loop, until the box closes; the app keeps running through DispatchMessage.
        let mut m: MSG = std::mem::zeroed();
        while IsWindow(dlg) != 0 && GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(dlg, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        KEY_WIN.with(|k| k.set(null_mut()));
        if m.message == WM_QUIT {
            PostQuitMessage(m.wParam as i32);
        }
        DeleteObject(font);
    }
    if let Some(key) = KEY_BOX.with(|k| k.borrow_mut().2.take()) {
        with(|a| {
            let gone = key.is_empty();
            match p {
                Provider::Groq => a.s.groq_key = key,
                Provider::Gemini => a.s.gemini_key = key,
            }
            if gone && a.s.provider == p {
                a.s.engine = EngineMode::Offline;
            }
            if !gone {
                a.s.provider = p;
                if a.s.engine == EngineMode::Offline {
                    a.s.engine = EngineMode::Both;
                }
            }
            a.s.save();
            if gone {
                a.notify("Key hata di", "Is engine ki key hata di gayi.");
            } else {
                a.notify(
                    "Online key save ho gayi",
                    &format!("Engine: Dono (Offline + {}). Right-click > Engine se badal sakte ho.", if p == Provider::Groq { "Groq" } else { "Gemini" }),
                );
            }
        });
    }
}
