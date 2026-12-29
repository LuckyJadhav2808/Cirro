#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORE_DIR="$ROOT/core"
MODE="${1:-desktop}"

build_desktop() {
  echo "Building stowage-core (release) for host platform..."
  (cd "$CORE_DIR" && cargo build --release --locked)
  echo "Done. Library output is in $CORE_DIR/target/release/"
}

build_android() {
  if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
    echo "Error: ANDROID_NDK_HOME must be set to your Android NDK path." >&2
    exit 1
  fi

  local host_tag
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64)  host_tag="linux-x86_64" ;;
    Darwin-x86_64) host_tag="darwin-x86_64" ;;
    Darwin-arm64)  host_tag="darwin-x86_64" ;;
    MINGW*|MSYS*)  host_tag="windows-x86_64" ;;
    *)
      echo "Unsupported host platform: $(uname -s)-$(uname -m)" >&2
      exit 1
      ;;
  esac

  local toolchain="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host_tag/bin"
  if [[ ! -d "$toolchain" ]]; then
    echo "Error: NDK LLVM toolchain not found at $toolchain" >&2
    exit 1
  fi

  local api="${ANDROID_API_LEVEL:-24}"
  local jni_dir="$ROOT/flutter_app/android/app/src/main/jniLibs"
  mkdir -p "$jni_dir/arm64-v8a" "$jni_dir/x86_64"

  echo "Adding Rust Android targets (if missing)..."
  rustup target add aarch64-linux-android x86_64-linux-android

  echo "Building stowage-core for arm64-v8a (API $api)..."
  (
    cd "$CORE_DIR"
    export CC_aarch64_linux_android="$toolchain/aarch64-linux-android${api}-clang"
    export AR_aarch64_linux_android="$toolchain/llvm-ar"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$toolchain/aarch64-linux-android${api}-clang"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
    cargo build --release --locked --lib --target aarch64-linux-android
  )
  cp "$CORE_DIR/target/aarch64-linux-android/release/libstowage_core.so" "$jni_dir/arm64-v8a/"

  echo "Building stowage-core for x86_64 (API $api)..."
  (
    cd "$CORE_DIR"
    export CC_x86_64_linux_android="$toolchain/x86_64-linux-android${api}-clang"
    export AR_x86_64_linux_android="$toolchain/llvm-ar"
    export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$toolchain/x86_64-linux-android${api}-clang"
    export CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
    cargo build --release --locked --lib --target x86_64-linux-android
  )
  cp "$CORE_DIR/target/x86_64-linux-android/release/libstowage_core.so" "$jni_dir/x86_64/"

  echo "Done. Android libraries copied to $jni_dir/"
}

case "$MODE" in
  desktop) build_desktop ;;
  android) build_android ;;
  *)
    echo "Usage: $0 [desktop|android]" >&2
    exit 1
    ;;
esac
