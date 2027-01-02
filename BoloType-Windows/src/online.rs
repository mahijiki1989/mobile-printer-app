//! The online engine: a finished sentence's audio is sent to Whisper Large-v3 (Groq's OpenAI-compatible API, with
//! the user's own key), and its text replaces the offline one. Without internet the offline text stays.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// Whisper Large-v3 on Groq (OpenAI-compatible transcription API).
    Groq,
    /// Google Gemini (generateContent with the audio inline).
    Gemini,
}

#[derive(Clone, Debug)]
pub struct Online {
    pub provider: Provider,
    pub key: String,
    pub url: String,
    pub model: String,
}

impl Online {
    pub fn groq(key: &str) -> Online {
        Online {
            provider: Provider::Groq,
            key: key.trim().to_string(),
            url: std::env::var("BOLO_ONLINE_URL").unwrap_or_else(|_| "https://api.groq.com/openai/v1/audio/transcriptions".into()),
            model: "whisper-large-v3".into(),
        }
    }

    pub fn gemini(key: &str) -> Online {
        let model = "gemini-2.5-flash".to_string();
        Online {
            provider: Provider::Gemini,
            key: key.trim().to_string(),
            url: std::env::var("BOLO_ONLINE_URL")
                .unwrap_or_else(|_| format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent")),
            model,
        }
    }
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        o.push(T[(n >> 18) as usize & 63] as char);
        o.push(T[(n >> 12) as usize & 63] as char);
        o.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    o
}

fn http_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(401 | 403, _) => "Online key galat hai ya band hai. Nayi key daalo.".into(),
        ureq::Error::Status(429, _) => "Online engine ki free limit abhi poori ho gayi; thodi der offline chalega.".into(),
        ureq::Error::Status(c, r) => {
            let body = r.into_string().unwrap_or_default();
            if body.contains("API_KEY_INVALID") || body.contains("API key not valid") {
                return "Online key galat hai. Nayi key daalo.".into();
            }
            if c == 402 || body.contains("RESOURCE_EXHAUSTED") {
                return "Online engine ki free limit abhi poori ho gayi; thodi der offline chalega.".into();
            }
            format!("Online engine error {c}: {}", body.chars().take(160).collect::<String>())
        }
        e => format!("Internet nahi mila ({e})"),
    }
}

/// Gemini: the audio goes inline with an instruction to write exactly what was said.
fn gemini(cfg: &Online, audio: &[f32], lang: &str) -> Result<String, String> {
    let how = if lang == "en" {
        "The speech is English (Indian accent). Write it in English."
    } else {
        "The speech is Hindi, often mixed with English words (Hinglish). Write Hindi words in Devanagari and English \
         words in English (Latin) letters, as Indians type Hinglish. Use । for a Hindi full stop."
    };
    let prompt = format!(
        "Transcribe this speech exactly, word for word, with normal punctuation. {how} Do not translate, do not \
         answer or comment, do not add anything. Output only the transcript. If there is no speech, output nothing."
    );
    let body = serde_json::json!({
        "contents": [{ "parts": [
            { "text": prompt },
            { "inline_data": { "mime_type": "audio/wav", "data": base64(&wav16(audio)) } }
        ]}],
        "generationConfig": { "temperature": 0, "thinkingConfig": { "thinkingBudget": 0 } }
    });
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
    let resp = agent
        .post(&cfg.url)
        .set("x-goog-api-key", &cfg.key)
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .map_err(http_error)?;
    let text = resp.into_string().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut out = String::new();
    if let Some(parts) = v.pointer("/candidates/0/content/parts").and_then(|p| p.as_array()) {
        for p in parts {
            if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
                out.push_str(t);
            }
        }
    }
    Ok(out.trim().to_string())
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
    if cfg.provider == Provider::Gemini {
        return gemini(cfg, audio, lang);
    }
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
    #[cfg(test)]
    let _ = base64(b"");
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    body.extend_from_slice(&wav16(audio));
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    let resp = agent
        .post(&cfg.url)
        .set("Authorization", &format!("Bearer {}", cfg.key))
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .send_bytes(&body);
    let resp = resp.map_err(http_error)?;
    let body = resp.into_string().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let t = v.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string();
    Ok(t)
}

#[cfg(test)]
mod tests {
    #[test]
    fn b64() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
    }
}
