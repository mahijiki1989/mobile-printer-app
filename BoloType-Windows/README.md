# BoloType for Windows

Offline Hindi and English voice typing in any Windows app. It is a floating mic bubble: click it (or press
**Ctrl + Alt + Space**) and speak, and the words are typed live where the cursor is, in Word, Notepad, a browser or
any other app.

- **Portable:** a single `BoloType.exe` (~75 MB) with the TinyASR models inside, and nothing to install. Settings go in
  a `BoloType-data` folder next to the exe, or in `%APPDATA%\BoloType` if that folder can't be written.
- **Continuous:** it keeps listening through pauses. It turns itself off only after 5 minutes without speech.
- **Follows the app:** if the app it types into is minimized, or another window comes to the front, it stops at once.
  Nothing more is typed, and what was typed stays.
- **Languages:** Hindi, English, or Auto (tinylid picks Hindi or English). Change it from the right-click menu.
- **Engines:** right-click > Engine. **Offline** (TinyASR, no internet), **Online** (only the online engine; if it
  fails, the offline text is used), or **Dono** (offline text at once, replaced by the online text about a second
  later). Online providers, each with the user's own free key: **Groq** (Whisper Large-v3) and **Google Gemini**
  (`gemini-flash-latest`). "Groq/Gemini key daalo..." opens a box to paste the key (Ctrl+V or "Paste karo").
- **Voice stop:** saying "रुक जाओ", "रुको", "stop", "स्टॉप" or "बंद करो" at the end of what you say ends the
  dictation. The command is not typed.
- **Any font:** text is pasted through the clipboard (Ctrl+V), which every app reads correctly; the user's clipboard
  is put back afterwards, and the pasted text is kept out of the clipboard history. In Word it types keys instead
  (right-click > Likhne ka tareeka changes this). For the legacy **Kruti Dev 010** font choose right-click > Hindi font
  > Kruti Dev 010: Hindi is then written in that font's encoding (`src/krutidev.rs`).
- Windows 10 and 11, x64. Per-monitor DPI aware.

## Build

On Linux, cross-compiled:

```sh
../BoloType/scripts/fetch_models.sh          # the model files (or set BOLO_MODELS to their folder)
sudo apt-get install mingw-w64
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
# -> target/x86_64-pc-windows-gnu/release/bolotype.exe
```

## Test without a microphone

- `bolotype --selftest file.wav [out.txt] [--lang hi|en|auto]` transcribes a WAV the way a live dictation does, and
  checks that the live typing ends with the same text. It works on Linux too (`cargo build --release`).
- `BOLO_ONLINE_KEY=... [BOLO_ONLINE_URL=...]` adds the online engine (Groq; with `BOLO_GEMINI=1`, Gemini) to a
  self-test, and `BOLO_ONLINE_ONLY=1` tests the online-only mode.
- `bolotype.exe --wav file.wav` plays that file instead of the microphone.
