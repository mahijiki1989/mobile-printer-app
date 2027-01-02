# BoloType — offline Hindi + English voice typing (Android)

Speak and it types, in any app, without internet. Built on **TinyASR** by Telegram
(Apache-2.0, https://huggingface.co/TelegramMessenger/TinyASR, runtime https://github.com/dkaraush/tinyasr).

- **Voice keyboard** (like Gboard's mic): big mic button, live text while you speak, punctuation / space / delete / enter, one tap back to your normal keyboard.
- **Floating bubble** over every app: tap to talk, long-press to change language, drag anywhere. Text is typed into the focused field (Accessibility), or copied if that's off.
- Languages: Hindi (`hi-mr-ur` model, Hinglish English words stay in Latin), English (`en-ru-uk`), or Auto (tinylid picks hi/en).
- 100% on-device: models ~65 MB inside the APK, ~120 MB RAM each.

## Build
```bash
./native/build_native.sh        # Rust tinyasr + JNI -> app/src/main/jniLibs/{arm64-v8a,x86_64}/libbolo.so
./scripts/fetch_models.sh       # models -> app/src/main/assets/models (gz)
./gradlew assembleRelease       # app/build/outputs/apk/release/app-release.apk
```
Needs Rust with the Android targets, the Android SDK (platform 35) and NDK r27.

## Debug test hook
Debug builds accept a WAV in place of the mic:
`adb shell am broadcast -a com.bolotype.app.DEBUG_WAV -n com.bolotype.app/.DebugFeedReceiver --es wav /path/x.wav --es lang hi --ez start true` (log tag `BoloDebug`).
