//! The speech side, the same on every platform: loads the TinyASR models and turns 16 kHz audio into the text of a
//! dictation. It runs on its own thread and is driven by [`Cmd`]s; it answers with [`Out`]s.
//!
//! The text of a dictation is always sent whole ([`Out::Text`]): the final words and then the words not final yet.
//! The typing side only has to make what it typed equal to that text.

use std::io::Read;
use crate::online::{self, Online};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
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
    /// `online`: the online engine, if on. `offline_text`: show the offline words (live); off in online-only mode,
    /// where a sentence appears when the online engine answers (or with the offline words if it fails).
    Start { id: u32, mode: Mode, fallback: &'static str, online: Option<Online>, offline_text: bool },
    /// The online engine's text for sentence `seg` (internal).
    Online { id: u32, gen: u32, seg: usize, text: Result<String, String> },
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
    /// The online engine failed (no internet, bad key); the offline text stays.
    OnlineError { id: u32, message: String },
    /// No speech for a long time: the dictation turned itself off.
    IdleOff { id: u32 },
    /// Only silence for the first seconds: the microphone may be blocked.
    Silent { id: u32 },
    /// The user said "stop" / "रुक जाओ": listening ended; the last words are being finished.
    VoiceStop { id: u32 },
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
    /// Final sentences (text, joined to the previous one without a space).
    segs: Vec<Seg>,
    offline_text: bool,
    /// The user said a stop command.
    voice_stop: bool,
    /// Changes when the sentences are thrown away (language switch), so late online answers are ignored.
    gen: u32,
    online: Option<Online>,
    me: Sender<Cmd>,
    /// Audio of the current session from sample `cut` on, not yet sent online.
    sess_audio: Vec<f32>,
    cut: usize,
    pending: usize,
    finishing: Option<Instant>,
    online_err: bool,
    online_off_until: Option<Instant>,
    /// Words not final yet.
    partial: String,
    /// Audio kept while the language may still change (auto mode).
    audio: Vec<f32>,
    locked: bool,
    /// Auto mode: the current session's recent audio (from session sample `recent_start`), so that a sentence said
    /// in the other language can be heard again with that language's model.
    recent: Vec<f32>,
    recent_start: usize,
    /// A sentence just committed, to check its language: (index, start s, end s).
    check_seg: Option<(usize, f32, f32)>,
    sure: bool,
    next_check: usize,
    total: usize,
    sess_len: usize,
    quiet: usize,
    /// Samples with voice (auto mode checks the language after enough of them).
    voiced: usize,
    loud: bool,
    sent: String,
}

/// "." after Devanagari becomes the Hindi full stop "।".
fn hindi_stops(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut prev: Option<char> = None;
    for c in t.chars() {
        if c == '.' && prev.is_some_and(|p| ('\u{0900}'..='\u{097F}').contains(&p)) {
            out.push('।');
        } else {
            out.push(c);
        }
        prev = Some(c);
    }
    out
}

struct Seg {
    text: String,
    /// Written without a space before it.
    join: bool,
    /// Shown: always with offline text on, else once the online engine answered (or failed).
    ready: bool,
    /// Ended with a stop command (taken out): take it out of the online answer too.
    stop: bool,
}

/// Spoken commands that end the dictation, as normalized words. They count only said on their own: as the whole
/// sentence, or after a pause (a comma or full stop before them), so "bus stop" or "खिड़की बंद करो" are just text.
const STOP_WORDS: [&str; 16] = [
    "stop", "स्टॉप", "स्टाप", "रुक जाओ", "रुको", "रुक जाइए", "रुक जाइये", "रुक जा", "बंद करो", "बस करो", "stop typing",
    "स्टॉप टाइपिंग", "stop it", "band karo", "ruk jao", "रुक जाओ बस",
];

const CLAUSE_END: [char; 7] = [',', '.', '!', '?', '।', '॥', ';'];

fn norm(s: &str) -> String {
    s.chars()
        .map(|c| if ".,!?।॥;:'\"-()".contains(c) { ' ' } else { c })
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_stop(clause: &str) -> bool {
    let n = norm(clause);
    !n.is_empty() && STOP_WORDS.contains(&n.as_str())
}

/// The sentence before a stop command ends with a full stop.
fn end_sentence(mut t: String) -> String {
    let t2 = t.trim_end();
    t.truncate(t2.len());
    match t.chars().last() {
        None => t,
        Some(c) if ['.', '!', '?', '।'].contains(&c) => t,
        Some(c) => {
            t.push(if ('\u{0900}'..='\u{097F}').contains(&c) { '।' } else { '.' });
            t
        }
    }
}

/// If the last clause of `text` is a stop command, the text before it.
fn strip_stop(text: &str) -> Option<String> {
    let t = text.trim_end_matches(|c: char| c.is_whitespace() || CLAUSE_END.contains(&c));
    let (before, clause) = match t.rfind(CLAUSE_END) {
        Some(i) => {
            let c = t[i..].chars().next().unwrap();
            (&t[..i + c.len_utf8()], &t[i + c.len_utf8()..])
        }
        None => ("", t),
    };
    if !is_stop(clause) {
        return None;
    }
    Some(end_sentence(before.trim_end_matches(|c: char| c.is_whitespace() || c == ',' || c == ';').to_string()))
}

/// The sentence ends with a stop command said after a short pause (or one that can only be a command, like "stop"
/// after Hindi words): the text before it.
fn paused_stop(w: &[Word], text: &str) -> Option<String> {
    let n = w.len();
    for k in 1..=3.min(n.saturating_sub(1)) {
        let tail: Vec<&str> = w[n - k..].iter().map(|w| w.text.as_str()).collect();
        let cmd = norm(&tail.join(" "));
        if !STOP_WORDS.contains(&cmd.as_str()) {
            continue;
        }
        let gap = w[n - k].start - w[n - k - 1].end;
        let hindi_before = w[..n - k].iter().any(|w| w.text.chars().any(|c| ('\u{0900}'..='\u{097F}').contains(&c)));
        let sure = matches!(cmd.as_str(), "रुक जाओ" | "रुक जाइए" | "रुक जाइये" | "stop typing" | "स्टॉप टाइपिंग" | "स्टॉप" | "स्टाप")
            || (cmd == "stop" && hindi_before);
        if gap >= 0.3 || sure {
            // Cut the text before the last k words.
            let words: Vec<&str> = text.split_whitespace().collect();
            let mut keep = words.len();
            let mut left = k;
            while keep > 0 && left > 0 {
                keep -= 1;
                if !norm(words[keep]).is_empty() {
                    left -= 1;
                }
            }
            let t = words[..keep].join(" ");
            return Some(end_sentence(t.trim_end_matches([',', ';', ' ']).to_string()));
        }
    }
    None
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
                    let (mut t, join) = self.words(&w);
                    if t.is_empty() || drop_commits || self.voice_stop {
                        continue;
                    }
                    // "... रुक जाओ": the command is not written, and listening ends.
                    let mut stop = false;
                    if let Some(rest) = strip_stop(&t).or_else(|| paused_stop(&w, &t)) {
                        self.voice_stop = true;
                        stop = true;
                        t = rest;
                        if t.is_empty() {
                            committed = true;
                            continue;
                        }
                    }
                    let ready = self.offline_text || self.online.is_none() || self.online_off();
                    self.segs.push(Seg { text: t, join, ready, stop });
                    if self.auto && self.locked {
                        self.check_seg = Some((self.segs.len() - 1, w.first().map_or(0.0, |w| w.start), w.last().map_or(0.0, |w| w.end)));
                    }
                    committed = true;
                    let start = w.first().map(|w| w.start).unwrap_or(0.0);
                    let end = w.last().map(|w| w.end).unwrap_or(0.0);
                    self.send_online(self.segs.len() - 1, start, end);
                }
                // Only sent with tinypar, which is not loaded; it would also cover this session only.
                Event::Replace(_) => {}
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

    fn fin(&self) -> String {
        let mut s = String::new();
        for sg in &self.segs {
            if !sg.ready {
                break; // keep the order: later sentences wait for this one
            }
            let (t, join) = (&sg.text, sg.join);
            if t.is_empty() {
                continue;
            }
            if !s.is_empty() && !join && !t.starts_with(['.', ',', '!', '?', '।', ';', ':']) {
                s.push(' ');
            }
            s.push_str(t);
        }
        s
    }

    /// Sends the audio of sentence `seg`, from `start_s` to `end_s` s of the session, to the online engine. The
    /// silence before it is left out.
    fn send_online(&mut self, seg: usize, start_s: f32, end_s: f32) {
        let Some(cfg) = self.online.clone() else { return };
        let end = (((end_s + 0.35) * RATE as f32) as usize).min(self.sess_len);
        if end <= self.cut || self.online_off() {
            self.segs[seg].ready = true;
            return;
        }
        let start = (((start_s - 0.3).max(0.0) * RATE as f32) as usize).clamp(self.cut, end);
        let skip = (start - self.cut).min(self.sess_audio.len());
        self.sess_audio.drain(..skip);
        self.cut = start;
        let take = (end - self.cut).min(self.sess_audio.len());
        let audio: Vec<f32> = self.sess_audio.drain(..take).collect();
        self.cut = end;
        if audio.len() < RATE * 3 / 10 {
            self.segs[seg].ready = true;
            return;
        }
        self.pending += 1;
        let (id, gen, lang, me) = (self.id, self.gen, self.lang, self.me.clone());
        let hint = self.segs[seg].text.clone();
        std::thread::spawn(move || {
            let text = online::transcribe(&cfg, &audio, lang, &hint);
            let _ = me.send(Cmd::Online { id, gen, seg, text });
        });
    }

    /// The online engine's answer for a sentence.
    fn online_text(&mut self, gen: u32, seg: usize, text: Result<String, String>, out: &dyn Fn(Out)) {
        if gen != self.gen {
            return;
        }
        self.pending = self.pending.saturating_sub(1);
        match text {
            Ok(t) => {
                let lang = self.lang;
                let Some(s) = self.segs.get_mut(seg) else { return };
                s.ready = true;
                let mut t = t.trim().to_string();
                if lang == "hi" {
                    t = hindi_stops(&t);
                }
                // A stop command said at the end of the sentence is not written.
                if s.stop {
                    if let Some(rest) = strip_stop(&t) {
                        t = rest;
                    }
                }
                // The online engine can invent words from noise: keep the offline text if the answer is empty or far
                // longer.
                if !t.is_empty() && t.chars().count() <= s.text.chars().count() * 3 + 20 {
                    s.text = t;
                }
            }
            Err(e) => {
                if let Some(s) = self.segs.get_mut(seg) {
                    s.ready = true;
                }
                // Offline text for a while: no waiting for answers that would fail too.
                self.online_off_until = Some(Instant::now() + Duration::from_secs(30));
                if !self.online_err {
                    self.online_err = true;
                    out(Out::OnlineError { id: self.id, message: e });
                }
            }
        }
        self.send_text(out);
    }

    fn online_off(&self) -> bool {
        self.online_off_until.is_some_and(|t| Instant::now() < t)
    }

    /// Everything is shown, answered by the online engine or not.
    fn flush_all(&mut self, out: &dyn Fn(Out)) {
        for s in &mut self.segs {
            s.ready = true;
        }
        self.send_text(out);
    }

    fn text(&self) -> String {
        let fin = self.fin();
        let p = if self.offline_text { self.partial.trim() } else { "" };
        if p.is_empty() {
            fin
        } else if fin.is_empty() {
            p.to_string()
        } else if p.starts_with(['.', ',', '!', '?', '।', ';', ':']) {
            format!("{fin}{p}")
        } else {
            format!("{fin} {p}")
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
            self.voiced += x.len();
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
        if self.auto {
            self.recent.extend_from_slice(x);
            // Keep at most 60 s.
            if self.recent.len() > RATE * 60 {
                let d = self.recent.len() - RATE * 60;
                self.recent.drain(..d);
                self.recent_start += d;
            }
        }
        if self.online.is_some() {
            self.sess_audio.extend_from_slice(x);
        }
        if let Some(s) = self.sess.as_mut() {
            let ev = s.push(x);
            self.sess_len += x.len();
            self.handle(ev, false);
        }
        self.check_lang(out);
        if !self.locked {
            if let Some(&(at, p)) = CHECKS.get(self.next_check) {
                if self.voiced >= at {
                    self.next_check += 1;
                    self.detect(p, self.next_check == CHECKS.len(), out);
                }
            }
        }
        // A long session is renewed while nothing is open: its words are all final.
        if self.sess_len >= RENEW_AFTER && self.partial.is_empty() && self.locked && self.quiet >= RATE / 2 {
            match session(self.eng, self.lang) {
                Ok(s) => {
                    self.sess = Some(s);
                    self.sess_len = 0;
                    self.sess_audio.clear();
                    self.cut = 0;
                    self.recent.clear();
                    self.recent_start = 0;
                }
                Err(e) => out(Out::Error { id: self.id, message: e }),
            }
        }
        // "रुक जाओ" said by itself, then half a second of quiet: stop without waiting for the sentence end.
        if !self.voice_stop && self.quiet >= RATE * 7 / 10 && is_stop(&self.partial) {
            self.voice_stop = true;
            self.partial.clear();
        }
        self.send_text(out);
        self.quiet < IDLE_OFF
    }

    /// Auto mode, once the language is set: a sentence said in the other language is heard again with that
    /// language's model, which then goes on listening.
    fn check_lang(&mut self, out: &dyn Fn(Out)) {
        let Some((seg, start_s, end_s)) = self.check_seg.take() else { return };
        let a = ((start_s - 0.15).max(0.0) * RATE as f32) as usize;
        let b = ((end_s + 0.1) * RATE as f32) as usize;
        if a < self.recent_start || b <= a {
            return;
        }
        let (ia, ib) = (a - self.recent_start, (b - self.recent_start).min(self.recent.len()));
        if ib <= ia || ib - ia < RATE * 6 / 5 {
            return; // too short to tell
        }
        let r = self.eng.lid.detect(&self.recent[ia..ib], &["hi", "en"]);
        let Some((c, p)) = r else { return };
        let code = if c.starts_with("en") { "en" } else { "hi" };
        if code == self.lang || p < 0.8 {
            // Same language: the audio before this sentence is no longer needed.
            let keep_from = ia.min(self.recent.len());
            self.recent.drain(..keep_from);
            self.recent_start += keep_from;
            return;
        }
        let tail = self.recent[ia..].to_vec();
        // Sentences before this one keep their text; this one and later are heard again.
        for s in &mut self.segs {
            s.ready = true;
        }
        self.segs.truncate(seg);
        self.gen += 1;
        self.pending = 0;
        self.partial.clear();
        self.lang = code;
        out(Out::Lang { id: self.id, lang: code });
        match session(self.eng, code) {
            Ok(mut s) => {
                if self.online.is_some() {
                    self.sess_audio = tail.clone();
                }
                self.cut = 0;
                let ev = s.push(&tail);
                self.sess_len = tail.len();
                self.recent = tail;
                self.recent_start = 0;
                self.sess = Some(s);
                self.handle(ev, false);
                // The sentence heard again is in this language now: no second check.
                self.check_seg = None;
            }
            Err(e) => {
                self.sess = None;
                out(Out::Error { id: self.id, message: e });
            }
        }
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
            self.segs.clear();
            // The audio is heard again in the new language: a stop command in it sets this again.
            self.voice_stop = false;
            self.gen += 1;
            self.pending = 0;
            self.partial.clear();
            if self.online.is_some() {
                self.sess_audio = self.audio.clone();
            }
            self.cut = 0;
            self.recent = self.audio.clone();
            self.recent_start = 0;
            self.check_seg = None;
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
        let nothing_open = self.partial.trim().is_empty() && self.quiet >= RATE / 2;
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
pub fn run(rx: Receiver<Cmd>, me: Sender<Cmd>, out: impl Fn(Out)) {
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
    loop {
        // A finished dictation waits for the online engine's last answers (they time out in 12-15 s).
        if cur.as_ref().is_some_and(|d| d.finishing.is_some_and(|t| d.pending == 0 || t.elapsed() > Duration::from_secs(16))) {
            let mut d = cur.take().unwrap();
            d.flush_all(out);
            out(Out::Ended { id: d.id });
        }
        let c = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match c {
            Cmd::Quit => return,
            Cmd::Online { id, gen, seg, text } => {
                if let Some(d) = cur.as_mut().filter(|d| d.id == id) {
                    d.online_text(gen, seg, text, out);
                }
            }
            Cmd::Start { id, mode, fallback, online, offline_text } => {
                if let Some(mut d) = cur.take() {
                    d.flush_all(out);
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
                    segs: Vec::new(),
                    offline_text: offline_text || online.is_none(),
                    voice_stop: false,
                    gen: 0,
                    online,
                    me: me.clone(),
                    sess_audio: Vec::new(),
                    cut: 0,
                    pending: 0,
                    finishing: None,
                    online_err: false,
                    online_off_until: None,
                    partial: String::new(),
                    audio: Vec::new(),
                    locked: mode != Mode::Auto,
                    recent: Vec::new(),
                    recent_start: 0,
                    check_seg: None,
                    sure: false,
                    next_check: 0,
                    total: 0,
                    sess_len: 0,
                    quiet: 0,
                    voiced: 0,
                    loud: false,
                    sent: String::new(),
                });
            }
            Cmd::Audio { id, samples } => {
                if let Some(d) = cur.as_mut().filter(|d| d.id == id && d.finishing.is_none()) {
                    let go_on = d.push(&samples, out);
                    if d.voice_stop {
                        out(Out::VoiceStop { id });
                        d.finish(out);
                        d.finishing = Some(Instant::now());
                    } else if !go_on {
                        d.finish(out);
                        out(Out::IdleOff { id });
                        d.finishing = Some(Instant::now());
                    }
                }
            }
            Cmd::Stop { id } => {
                if let Some(d) = cur.as_mut().filter(|d| d.id == id && d.finishing.is_none()) {
                    d.finish(out);
                    d.finishing = Some(Instant::now());
                }
            }
            Cmd::Cancel { id } => {
                if let Some(d) = cur.as_ref().filter(|d| d.id == id) {
                    if d.auto && d.sure {
                        out(Out::AutoLang(d.lang));
                    }
                    cur = None;
                    out(Out::Ended { id });
                }
            }
        }
    }
}

#[cfg(test)]
mod stop_tests {
    use super::strip_stop;
    #[test]
    fn stops() {
        assert_eq!(strip_stop("रुक जाओ").as_deref(), Some(""));
        assert_eq!(strip_stop("रुक जाओ ।").as_deref(), Some(""));
        assert_eq!(strip_stop("Stop.").as_deref(), Some(""));
        assert_eq!(strip_stop("कल सुबह मिलते हैं, स्टॉप").as_deref(), Some("कल सुबह मिलते हैं।"));
        assert_eq!(strip_stop("मैं घर जा रहा हूँ। रुको।").as_deref(), Some("मैं घर जा रहा हूँ।"));
        assert_eq!(strip_stop("हाँ,रुको").as_deref(), Some("हाँ।"));
        assert_eq!(strip_stop("I will wait at the bus stop."), None);
        assert_eq!(strip_stop("खिड़की बंद करो।"), None);
        assert_eq!(strip_stop("please don't stop"), None);
        assert_eq!(strip_stop("बस"), None);
        assert_eq!(strip_stop("नमस्ते"), None);
    }
}
