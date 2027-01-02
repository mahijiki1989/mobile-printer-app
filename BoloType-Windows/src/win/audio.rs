//! The microphone (WASAPI through cpal), turned into mono 16 kHz pieces for the engine.
//! With `--wav <file>` a WAV file is played in real time instead, for tests.

use crate::engine::{Cmd, RATE};
use crate::resample::Resampler;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

pub enum Mic {
    Live(#[allow(dead_code)] cpal::Stream),
    File(Arc<AtomicBool>),
}

impl Drop for Mic {
    fn drop(&mut self) {
        if let Mic::File(stop) = self {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

/// Collects converted audio and sends it in pieces of ~20 ms.
struct Pump {
    id: u32,
    tx: Sender<Cmd>,
    rs: Resampler,
    ch: usize,
    mono: Vec<f32>,
    buf: Vec<f32>,
}

impl Pump {
    fn feed(&mut self, frames: impl Iterator<Item = f32>) {
        self.mono.clear();
        let ch = self.ch.max(1);
        let mut acc = 0.0;
        let mut k = 0;
        for v in frames {
            acc += v;
            k += 1;
            if k == ch {
                self.mono.push(acc / ch as f32);
                acc = 0.0;
                k = 0;
            }
        }
        let mono = std::mem::take(&mut self.mono);
        self.rs.process(&mono, &mut self.buf);
        self.mono = mono;
        if self.buf.len() >= RATE / 50 {
            let s = std::mem::take(&mut self.buf);
            let _ = self.tx.send(Cmd::Audio { id: self.id, samples: s });
        }
    }
}

/// Opens the default microphone for dictation `id`. `on_error` is called (any thread) if it fails later.
pub fn open(id: u32, tx: Sender<Cmd>, wav: Option<&str>, on_error: impl Fn(String) + Send + 'static) -> Result<Mic, String> {
    if let Some(path) = wav {
        let audio = crate::wav::read(path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            let step = RATE / 50;
            // The file, then silence until stopped, as a microphone would give.
            let mut i = 0usize;
            while !s2.load(Ordering::SeqCst) {
                let piece: Vec<f32> = (i..i + step).map(|k| audio.get(k).copied().unwrap_or(0.0)).collect();
                if tx.send(Cmd::Audio { id, samples: piece }).is_err() {
                    return;
                }
                i += step;
                let due = std::time::Duration::from_secs_f64(i as f64 / RATE as f64);
                if let Some(w) = due.checked_sub(t0.elapsed()) {
                    std::thread::sleep(w);
                }
            }
        });
        return Ok(Mic::File(stop));
    }
    let host = cpal::default_host();
    let dev = host.default_input_device().ok_or("Koi microphone nahi mila. Mic lagao ya Windows Sound settings mein input device chuno.")?;
    let cfg = dev.default_input_config().map_err(|e| format!("Mic khul nahi paaya: {e}"))?;
    let fmt = cfg.sample_format();
    let sc: cpal::StreamConfig = cfg.into();
    let mut pump = Pump { id, tx, rs: Resampler::new(sc.sample_rate.0, RATE as u32), ch: sc.channels as usize, mono: Vec::new(), buf: Vec::new() };
    let err = move |e: cpal::StreamError| on_error(format!("Mic band ho gaya: {e}"));
    let stream = match fmt {
        cpal::SampleFormat::F32 => dev.build_input_stream(&sc, move |d: &[f32], _: &_| pump.feed(d.iter().copied()), err, None),
        cpal::SampleFormat::I16 => dev.build_input_stream(&sc, move |d: &[i16], _: &_| pump.feed(d.iter().map(|&v| v as f32 / 32768.0)), err, None),
        cpal::SampleFormat::U16 => {
            dev.build_input_stream(&sc, move |d: &[u16], _: &_| pump.feed(d.iter().map(|&v| (v as f32 - 32768.0) / 32768.0)), err, None)
        }
        cpal::SampleFormat::I32 => {
            dev.build_input_stream(&sc, move |d: &[i32], _: &_| pump.feed(d.iter().map(|&v| v as f32 / 2147483648.0)), err, None)
        }
        f => return Err(format!("Mic ka format {f:?} support nahi hai")),
    }
    .map_err(|e| format!("Mic khul nahi paaya: {e}"))?;
    stream.play().map_err(|e| format!("Mic chalu nahi hua: {e}"))?;
    Ok(Mic::Live(stream))
}
