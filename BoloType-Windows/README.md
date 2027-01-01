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
- **Online engine (optional):** with a free Groq API key, each finished sentence is sent to Whisper Large-v3, and its
  text replaces the offline one about a second later. Without internet the offline text stays. To set it up,
  right-click the bubble and choose "Free online key kaise le?", then "Online key daalo" (the key is read from the
  clipboard).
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
- `BOLO_ONLINE_KEY=... [BOLO_ONLINE_URL=...]` adds the online engine to a self-test.
- `bolotype.exe --wav file.wav` plays that file instead of the microphone.
