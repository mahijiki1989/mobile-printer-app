//! BoloType for Windows: a floating mic bubble that types what you say (Hindi, English) into any app, offline.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod engine;
mod krutidev;
mod online;
mod resample;
mod typer;
mod wav;
#[cfg(windows)]
mod win;

/// Transcribes a WAV file the way a live dictation would (audio in small pieces), typing into a simulated field.
/// Returns the field's text and how many characters were erased on the way.
pub fn simulate(path: &str, mode: engine::Mode, chunk: usize, stop_after: bool, online: Option<online::Online>) -> Result<(String, usize, Vec<String>), String> {
    use engine::{Cmd, Out};
    let audio = wav::read(path)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let (otx, orx) = std::sync::mpsc::channel();
    let me = tx.clone();
    let t = std::thread::spawn(move || engine::run(rx, me, move |o| { let _ = otx.send(o); }));
    let offline_text = std::env::var("BOLO_ONLINE_ONLY").is_err();
    tx.send(Cmd::Start { id: 1, mode, fallback: "hi", online, offline_text }).unwrap();
    for c in audio.chunks(chunk) {
        tx.send(Cmd::Audio { id: 1, samples: c.to_vec() }).unwrap();
    }
    if stop_after {
        tx.send(Cmd::Stop { id: 1 }).unwrap();
    }
    let mut field = String::new();
    let mut erased = 0;
    let mut log = Vec::new();
    for o in orx.iter() {
        match o {
            Out::Text { text, .. } => {
                let (e, ins) = typer::diff(&field, &text);
                erased += e;
                for _ in 0..e {
                    field.pop();
                }
                field.push_str(&ins);
                assert_eq!(field, text);
            }
            Out::LoadFailed(e) => return Err(e),
            Out::Ended { .. } => break,
            Out::Level { .. } => {}
            other => log.push(format!("{other:?}")),
        }
    }
    let _ = tx.send(Cmd::Quit);
    let _ = t.join();
    Ok((field, erased, log))
}

fn cli() -> Option<i32> {
    let a: Vec<String> = std::env::args().collect();
    let i = a.iter().position(|x| x == "--selftest")?;
    let wavp = a.get(i + 1).cloned().unwrap_or_default();
    let outp = a.get(i + 2).filter(|s| !s.starts_with("--")).cloned();
    let mode = engine::Mode::from_key(a.iter().position(|x| x == "--lang").and_then(|k| a.get(k + 1)).map(|s| s.as_str()).unwrap_or("hi"));
    let t0 = std::time::Instant::now();
    let online = std::env::var("BOLO_ONLINE_KEY").ok().map(|k| if std::env::var("BOLO_GEMINI").is_ok() { online::Online::gemini(&k) } else { online::Online::groq(&k) });
    let res = simulate(&wavp, mode, 480, true, online);
    let report = match res {
        Ok((text, erased, log)) => format!("OK {:.1}s erased={erased}\n{}\n{text}\n", t0.elapsed().as_secs_f32(), log.join("\n")),
        Err(e) => format!("ERROR {e}\n"),
    };
    match outp {
        Some(p) => { let _ = std::fs::write(p, &report); }
        None => { use std::io::Write; let mut o = std::io::stdout(); let _ = o.write_all(report.as_bytes()); let _ = o.flush(); }
    }
    Some(0)
}

fn main() {
    if let Some(code) = cli() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    win::run();
    #[cfg(not(windows))]
    eprintln!("BoloType runs on Windows. Here: bolotype --selftest <file.wav> [out.txt] [--lang hi|en|auto]");
}
