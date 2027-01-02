#!/usr/bin/env bash
# Builds app/src/main/jniLibs/arm64-v8a/libbolo.so: the tinyasr Rust library (static) + the JNI bridge.
# Needs: Rust (rustup target add aarch64-linux-android) and the Android NDK (ANDROID_NDK_HOME or $ANDROID_HOME/ndk/<ver>).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
TINYASR_REV="${TINYASR_REV:-82df8aaa266baacd80f54f80459028dd24e55b31}"
WORK="${WORK:-$ROOT/build/tinyasr-src}"

NDK="${ANDROID_NDK_HOME:-}"
if [ -z "$NDK" ]; then NDK="$(ls -d "${ANDROID_HOME:-/opt/android-sdk}"/ndk/* | sort -V | tail -1)"; fi
BIN="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin"
API=26

if [ ! -d "$WORK/.git" ]; then
  mkdir -p "$(dirname "$WORK")"
  git clone --filter=blob:none --no-checkout https://github.com/dkaraush/tinyasr.git "$WORK"
  (cd "$WORK" && git sparse-checkout set --no-cone '/src/' '/include/' '/Cargo.toml' '/LICENSE' && git checkout -q "$TINYASR_REV")
fi

for ABI in arm64-v8a x86_64; do
  case $ABI in
    arm64-v8a) T=aarch64-linux-android; TV=AARCH64_LINUX_ANDROID; TU=aarch64_linux_android ;;
    x86_64)    T=x86_64-linux-android;  TV=X86_64_LINUX_ANDROID;  TU=x86_64_linux_android ;;
  esac
  rustup target add "$T" >/dev/null
  export CARGO_TARGET_${TV}_LINKER="$BIN/$T$API-clang"
  export CC_${TU}="$BIN/$T$API-clang"
  export AR_${TU}="$BIN/llvm-ar"
  (cd "$WORK" && cargo build --release --features c-api --target "$T")
  OUT="$ROOT/app/src/main/jniLibs/$ABI"
  mkdir -p "$OUT"
  "$BIN/$T$API-clang" -shared -fPIC -O2 -fvisibility=hidden \
    -I"$HERE/include" "$HERE/bolo_jni.c" \
    "$WORK/target/$T/release/libtinyasr.a" \
    -Wl,--gc-sections -Wl,-z,max-page-size=16384 -Wl,--exclude-libs,ALL \
    -llog -lm -ldl -o "$OUT/libbolo.so"
  "$BIN/llvm-strip" --strip-unneeded "$OUT/libbolo.so"
  ls -la "$OUT/libbolo.so"
done
