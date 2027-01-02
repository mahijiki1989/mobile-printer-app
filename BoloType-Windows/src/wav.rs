//! Reads a WAV file (PCM 16-bit or float 32-bit, any rate and channels) as mono 16 kHz, for tests.
use crate::resample::Resampler;

pub fn read(path: &str) -> Result<Vec<f32>, String> {
    let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let (mut fmt, mut ch, mut rate, mut bits) = (0u16, 1u16, 16000u32, 16u16);
    let mut data: Option<&[u8]> = None;
    let mut p = 12;
    while p + 8 <= b.len() {
        let id = &b[p..p + 4];
        let n = u32::from_le_bytes(b[p + 4..p + 8].try_into().unwrap()) as usize;
        let body = &b[p + 8..(p + 8 + n).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            fmt = u16::from_le_bytes([body[0], body[1]]);
            ch = u16::from_le_bytes([body[2], body[3]]).max(1);
            rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            bits = u16::from_le_bytes([body[14], body[15]]);
            if fmt == 0xFFFE && body.len() >= 26 {
                fmt = u16::from_le_bytes([body[24], body[25]]);
            }
        } else if id == b"data" {
            data = Some(body);
        }
        p += 8 + n + (n & 1);
    }
    let data = data.ok_or("no data chunk")?;
    let frames: Vec<f32> = match (fmt, bits) {
        (1, 16) => data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(),
        (3, 32) => data.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(),
        _ => return Err(format!("unsupported WAV format {fmt}/{bits}")),
    };
    let mono: Vec<f32> = frames.chunks_exact(ch as usize).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    let mut out = Vec::new();
    let mut r = Resampler::new(rate, 16000);
    r.process(&mono, &mut out);
    r.process(&vec![0.0; 2048], &mut out);
    Ok(out)
}
