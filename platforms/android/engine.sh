#!/bin/bash
# Builds the engine and puts it where Gradle looks for it.
# Needs the NDK, and the Rust target aarch64-linux-android.
set -euo pipefail
cd "$(dirname "$0")/../.."
ndk=${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -n 1)}}
bin=$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)
export CC_aarch64_linux_android="$bin/aarch64-linux-android30-clang"
export CXX_aarch64_linux_android="$bin/aarch64-linux-android30-clang++"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
cargo build --release --locked --target aarch64-linux-android -p nearlane-ffi
libraries=platforms/android/app/src/main/jniLibs/arm64-v8a
mkdir -p "$libraries"
cp "${CARGO_TARGET_DIR:-target}/aarch64-linux-android/release/libnearlane_ffi.so" "$libraries/"
