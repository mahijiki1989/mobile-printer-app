//! The online engine: a finished sentence's audio is sent to Whisper Large-v3 (Groq's OpenAI-compatible API, with
//! the user's own key), and its text replaces the offline one. Without internet the offline text stays.

use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Online {
    pub key: String,
    /// The transcription endpoint (OpenAI-compatible).
    pub url: String,
    pub model: String,
}

impl Online {
    pub fn groq(key: &str) -> Online {
        Online {
            key: key.trim().to_string(),
            url: std::env::var("BOLO_ONLINE_URL").unwrap_or_else(|_| "https://api.groq.com/openai/v1/audio/transcriptions".into()),
            model: "whisper-large-v3".into(),
        }
    }
}

fn wav16(audio: &[f32]) -> Vec<u8> {
    let n = audio.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + n as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes());
    b.extend_from_slice(&32000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&n.to_le_bytes());
    for v in audio {
        b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    b
}

/// Transcribes 16 kHz mono audio in `lang` ("hi" / "en"). `hint`: the offline text, as a spelling hint.
pub fn transcribe(cfg: &Online, audio: &[f32], lang: &str, hint: &str) -> Result<String, String> {
    let boundary = "----BoloTypeBoundary7MA4YWxkTrZu0gW";
    let mut body = Vec::new();
    let mut field = |name: &str, value: &str| {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    field("model", &cfg.model);
    field("language", lang);
    field("temperature", "0");
    field("response_format", "json");
    // Hinglish: English words stay in Latin letters, as people write them.
    let prompt = if lang == "hi" { "आज मेरी meeting बहुत अच्छी रही, फिर मैंने office का काम खत्म किया।" } else { "Hello, how are you? I'll send the report today." };
    field("prompt", prompt);
    let _ = hint;
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    body.extend_from_slice(&wav16(audio));
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    let resp = agent
        .post(&cfg.url)
        .set("Authorization", &format!("Bearer {}", cfg.key))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .send_bytes(&body);
    let resp = match resp {
        Ok(r) => r,
        Err(ureq::Error::Status(401, _)) | Err(ureq::Error::Status(403, _)) => return Err("Online key galat hai ya band hai. Nayi key daalo.".into()),
        Err(ureq::Error::Status(429, _)) => return Err("Online engine ki free limit abhi poori ho gayi; thodi der offline chalega.".into()),
        Err(ureq::Error::Status(c, r)) => return Err(format!("Online engine error {c}: {}", r.into_string().unwrap_or_default().chars().take(160).collect::<String>())),
        Err(e) => return Err(format!("Internet nahi mila ({e})")),
    };
    let body = resp.into_string().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let t = v.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string();
    Ok(t)
}
