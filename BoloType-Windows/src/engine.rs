//! The speech side, the same on every platform: loads the TinyASR models and turns 16 kHz audio into the text of a
//! dictation. It runs on its own thread and is driven by [`Cmd`]s; it answers with [`Out`]s.
//!
//! The text of a dictation is always sent whole ([`Out::Text`]): the final words and then the words not final yet.
//! The typing side only has to make what it typed equal to that text.

use std::io::Read;
use std::sync::mpsc::Receiver;
use tinyasr::{lid, Event, Files, Models, Options, Session, Word};

pub const RATE: usize = 16_000;

static HI_GZ: &[u8] = include_bytes!(concat!(env!("BOLO_MODELS_DIR"), "/hi-mr-ur.tzf.gz"));
static EN_GZ: &[u8] = include_bytes!(concat!(env!("BOLO_MODELS_DIR"), "/en-ru-uk.tzf.gz"));
static VAD_GZ: &[u8] = include_bytes!(concat!(env!("BOLO_MODELS_DIR"), "/silero_vad.onnx.gz"));
static LID_GZ: &[u8] = include_bytes!(concat!(env!("BOLO_MODELS_DIR"), "/tinylid.bin.gz"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Hindi,
    English,
    Auto,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Hindi => "hi",
            Mode::English => "en",
            Mode::Auto => "auto",
        }
    }
    pub fn from_key(s: &str) -> Mode {
        match s {
            "en" => Mode::English,
            "auto" => Mode::Auto,
            _ => Mode::Hindi,
        }
    }
}

pub enum Cmd {
    /// A new dictation. `fallback`: the language auto mode starts with ("hi" or "en").
    Start { id: u32, mode: Mode, fallback: &'static str },
    /// Mono 16 kHz audio of dictation `id`.
    Audio { id: u32, samples: Vec<f32> },
    /// Finish: the last words are written.
    Stop { id: u32 },
    /// Drop the dictation at once: nothing more is written.
    Cancel { id: u32 },
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Loaded,
    LoadFailed(String),
    /// The whole text of the dictation so far.
    Text { id: u32, text: String },
    /// The language in use ("hi" / "en").
    Lang { id: u32, lang: &'static str },
    /// Voice level (RMS) of the last audio.
    Level { id: u32, level: f32 },
    /// Auto mode was sure of this language: start with it next time.
    AutoLang(&'static str),
    Error { id: u32, message: String },
    /// No speech for a long time: the dictation turned itself off.
    IdleOff { id: u32 },
    /// Only silence for the first seconds: the microphone may be blocked.
    Silent { id: u32 },
    /// The dictation is over (after Stop, Cancel, IdleOff or an error).
    Ended { id: u32 },
}

fn gunzip(b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(b.len() * 2);
    flate2::read::GzDecoder::new(b).read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

pub struct Engine {
    hi: Models,
    en: Models,
    lid: lid::Model,
}

/// How many threads recognition uses: half the logical cores (the physical ones, about), 1..=4.
pub fn threads() -> usize {
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    (n / 2).clamp(1, 4)
}

impl Engine {
    pub fn load() -> Result<Engine, String> {
        let vad = gunzip(VAD_GZ)?;
        let t = threads();
        let load = |gz: &[u8]| -> Result<Models, String> {
            let asr = gunzip(gz)?;
            let mut m = Models::load(Files { asr: &asr, vad: &vad }).map_err(|e| e.to_string())?;
            m.set_threads(t);
            Ok(m)
        };
        let hi = load(HI_GZ)?;
        let en = load(EN_GZ)?;
        let mut lid = lid::Model::from_bytes(&gunzip(LID_GZ)?).map_err(|e| e.to_string())?;
        lid.set_vad(&vad).map_err(|e| e.to_string())?;
        lid.set_threads(t);
        Ok(Engine { hi, en, lid })
    }

    fn models(&self, lang: &str) -> &Models {
        if lang == "en" { &self.en } else { &self.hi }
    }
}

/// RMS above this is voice.
const VOICE_RMS: f32 = 0.008;
/// Turns itself off after this much time without speech.
const IDLE_OFF: usize = RATE * 60 * 5;
/// A session is renewed at a quiet moment after this much audio, to keep its memory small.
const RENEW_AFTER: usize = RATE * 60 * 8;
/// Auto mode: when to check the language, and how sure tinylid must be then.
const CHECKS: [(usize, f32); 3] = [(RATE * 3 / 2, 0.85), (RATE * 3, 0.72), (RATE * 5, 0.6)];

struct Dict<'a> {
    id: u32,
    eng: &'a Engine,
    auto: bool,
    lang: &'static str,
    sess: Option<Session<'a>>,
    /// Final words.
    fin: String,
    /// Words not final yet.
    partial: String,
    /// Audio kept while the language may still change (auto mode).
    audio: Vec<f32>,
    locked: bool,
    sure: bool,
    next_check: usize,
    total: usize,
    sess_len: usize,
    quiet: usize,
    loud: bool,
    sent: String,
}

fn session<'a>(eng: &'a Engine, lang: &str) -> Result<Session<'a>, String> {
    Session::new(eng.models(lang), lang, Options::default())
}

impl<'a> Dict<'a> {
    /// The words as text: spaces between them unless a word joins; a Hindi full stop after Devanagari.
    fn words(&self, w: &[Word]) -> (String, bool) {
        let mut s = String::new();
        let mut first_join = false;
        for (i, w) in w.iter().enumerate() {
            let mut t = w.text.clone();
            if self.lang == "hi" && t.ends_with('.') {
                let before = t[..t.len() - 1].chars().last();
                if before.is_some_and(|c| ('\u{0900}'..='\u{097F}').contains(&c)) {
                    t.pop();
                    t.push('।');
                }
            }
            if i == 0 {
                first_join = w.join;
            } else if !w.join {
                s.push(' ');
            }
            s.push_str(&t);
        }
        (s, first_join)
    }

    fn handle(&mut self, events: Vec<Event>, drop_commits: bool) {
        let mut partial = None;
        let mut committed = false;
        for e in events {
            match e {
                Event::Commit(w) => {
                    let (t, join) = self.words(&w);
                    if t.is_empty() || drop_commits {
                        continue;
                    }
                    if !self.fin.is_empty() && !join {
                        self.fin.push(' ');
                    }
                    self.fin.push_str(&t);
                    committed = true;
                }
                Event::Replace(w) => {
                    let (t, _) = self.words(&w);
                    self.fin = t;
                    committed = true;
                }
                Event::Partial { open, tail } => {
                    let (o, _) = self.words(&open);
                    let (t, tj) = self.words(&tail);
                    partial = Some(if t.is_empty() {
                        o
                    } else if o.is_empty() || tj {
                        o + &t
                    } else {
                        o + " " + &t
                    });
                }
                Event::Eou { .. } => {}
            }
        }
        if partial.is_none() && committed {
            partial = Some(String::new());
        }
        if let Some(p) = partial {
            self.partial = p;
        }
    }

    fn text(&self) -> String {
        let p = self.partial.trim();
        if p.is_empty() {
            self.fin.clone()
        } else if self.fin.is_empty() {
            p.to_string()
        } else if p.starts_with(['.', ',', '!', '?', '।', ';', ':']) {
            format!("{}{}", self.fin, p)
        } else {
            format!("{} {}", self.fin, p)
        }
    }

    fn send_text(&mut self, out: &dyn Fn(Out)) {
        let t = self.text();
        if t != self.sent {
            self.sent = t.clone();
            out(Out::Text { id: self.id, text: t });
        }
    }

    fn push(&mut self, x: &[f32], out: &dyn Fn(Out)) -> bool {
        let rms = (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt();
        out(Out::Level { id: self.id, level: rms });
        if rms >= VOICE_RMS {
            self.quiet = 0;
        } else {
            self.quiet += x.len();
        }
        if rms > 1e-5 {
            self.loud = true;
        }
        self.total += x.len();
        if self.total >= RATE * 3 && self.total - x.len() < RATE * 3 && !self.loud {
            out(Out::Silent { id: self.id });
        }
        if !self.locked {
            self.audio.extend_from_slice(x);
        }
        if let Some(s) = self.sess.as_mut() {
            let ev = s.push(x);
            self.sess_len += x.len();
            self.handle(ev, false);
        }
        if !self.locked {
            if let Some(&(at, p)) = CHECKS.get(self.next_check) {
                if self.audio.len() >= at {
                    self.next_check += 1;
                    self.detect(p, self.next_check == CHECKS.len(), out);
                }
            }
        }
        // A long session is renewed while nothing is open: its words are all final.
        if self.sess_len >= RENEW_AFTER && self.partial.is_empty() && self.locked {
            match session(self.eng, self.lang) {
                Ok(s) => {
                    self.sess = Some(s);
                    self.sess_len = 0;
                }
                Err(e) => out(Out::Error { id: self.id, message: e }),
            }
        }
        self.send_text(out);
        self.quiet < IDLE_OFF
    }

    /// Auto mode: switch when tinylid is sure enough; lock the language when sure, or at the last check.
    fn detect(&mut self, min_p: f32, last: bool, out: &dyn Fn(Out)) {
        let r = self.eng.lid.detect(&self.audio, &["hi", "en"]);
        let (code, p) = match &r {
            Some((c, p)) => (if c.starts_with("en") { "en" } else { "hi" }, *p),
            None => (self.lang, 0.0),
        };
        let confident = r.is_some() && p >= min_p;
        let guess = r.is_some() && last && p >= 0.4;
        if (confident || guess) && code != self.lang {
            self.lang = code;
            self.fin.clear();
            self.partial.clear();
            out(Out::Lang { id: self.id, lang: code });
            match session(self.eng, code) {
                Ok(mut s) => {
                    let ev = s.push(&self.audio);
                    self.sess_len = self.audio.len();
                    self.sess = Some(s);
                    self.handle(ev, false);
                }
                Err(e) => {
                    self.sess = None;
                    out(Out::Error { id: self.id, message: e });
                }
            }
        }
        if confident {
            self.sure = true;
        }
        if confident || last {
            self.locked = true;
            self.audio = Vec::new();
        }
    }

    fn finish(&mut self, out: &dyn Fn(Out)) {
        if !self.locked && self.auto && self.audio.len() > RATE / 2 {
            self.detect(0.6, true, out);
        }
        // With nothing open, finish() has only silence left, from which the Hindi model can invent a phrase.
        let nothing_open = self.partial.trim().is_empty();
        if let Some(mut s) = self.sess.take() {
            let ev = s.finish();
            self.handle(ev, nothing_open);
        }
        self.partial.clear();
        self.send_text(out);
        if self.auto && self.sure {
            out(Out::AutoLang(self.lang));
        }
    }
}

/// The engine thread: loads the models, then runs dictations one after the other.
pub fn run(rx: Receiver<Cmd>, out: impl Fn(Out)) {
    let eng = match Engine::load() {
        Ok(e) => e,
        Err(e) => {
            out(Out::LoadFailed(e.clone()));
            // Still answer, so the other side never waits.
            while let Ok(c) = rx.recv() {
                match c {
                    Cmd::Quit => return,
                    Cmd::Start { id, .. } => {
                        out(Out::Error { id, message: format!("Model load nahi hua: {e}") });
                        out(Out::Ended { id });
                    }
                    _ => {}
                }
            }
            return;
        }
    };
    out(Out::Loaded);
    let out = &out as &dyn Fn(Out);
    let mut cur: Option<Dict> = None;
    while let Ok(c) = rx.recv() {
        match c {
            Cmd::Quit => return,
            Cmd::Start { id, mode, fallback } => {
                if let Some(d) = cur.take() {
                    out(Out::Ended { id: d.id });
                }
                let lang = match mode {
                    Mode::Hindi => "hi",
                    Mode::English => "en",
                    Mode::Auto => fallback,
                };
                out(Out::Lang { id, lang });
                let sess = match session(&eng, lang) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        out(Out::Error { id, message: e });
                        out(Out::Ended { id });
                        continue;
                    }
                };
                cur = Some(Dict {
                    id,
                    eng: &eng,
                    auto: mode == Mode::Auto,
                    lang,
                    sess,
                    fin: String::new(),
                    partial: String::new(),
                    audio: Vec::new(),
                    locked: mode != Mode::Auto,
                    sure: false,
                    next_check: 0,
                    total: 0,
                    sess_len: 0,
                    quiet: 0,
                    loud: false,
                    sent: String::new(),
                });
            }
            Cmd::Audio { id, samples } => {
                if let Some(d) = cur.as_mut().filter(|d| d.id == id) {
                    if !d.push(&samples, out) {
                        d.finish(out);
                        out(Out::IdleOff { id });
                        out(Out::Ended { id });
                        cur = None;
                    }
                }
            }
            Cmd::Stop { id } => {
                if let Some(mut d) = cur.take_if(|d| d.id == id) {
                    d.finish(out);
                    out(Out::Ended { id });
                }
            }
            Cmd::Cancel { id } => {
                if cur.as_ref().is_some_and(|d| d.id == id) {
                    cur = None;
                    out(Out::Ended { id });
                }
            }
        }
    }
}
