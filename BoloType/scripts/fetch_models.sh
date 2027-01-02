#!/usr/bin/env bash
# Downloads the TinyASR models (Apache-2.0, huggingface.co/TelegramMessenger/TinyASR) into app/src/main/assets/models.
# Hindi: hi-mr-ur, English: en-ru-uk, plus Silero VAD (MIT) and tinylid (language auto-detect). Kept gzipped.
set -euo pipefail
DEST="$(cd "$(dirname "$0")/.." && pwd)/app/src/main/assets/models"
mkdir -p "$DEST"
FILES="hi-mr-ur.tzf.gz en-ru-uk.tzf.gz silero_vad.onnx.gz tinylid.bin.gz"
for f in $FILES; do
  [ -s "$DEST/$f" ] && { echo "have $f"; continue; }
  if [ -n "${TINYASR_LOCAL:-}" ] && [ -s "$TINYASR_LOCAL/models/$f" ]; then cp "$TINYASR_LOCAL/models/$f" "$DEST/$f.part";
  else
    curl -fL --retry 3 -o "$DEST/$f.part" "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/$f" ||
    curl -fL --retry 3 -o "$DEST/$f.part" "https://github.com/dkaraush/tinyasr/raw/main/models/$f"
  fi
  gzip -t "$DEST/$f.part" && mv "$DEST/$f.part" "$DEST/$f" && echo "got $f"
done
ls -la "$DEST"
