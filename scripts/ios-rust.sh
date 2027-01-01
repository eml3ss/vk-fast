#!/bin/sh
# Builds the Rust side of the iOS application on Linux and writes its Swift
# bindings:
#   scripts/ios-rust.sh [folder]      (by default target/ios)
# Leaves there libvk_fast_bridge.a and the sources `ios/` takes them from.
# Needs the iPhoneOS SDK (IOS_SDK, by default
# ~/.local/share/ios-sdk/iPhoneOS26.5.sdk), clang and ld64.lld.
set -eu
out=${1:-target/ios}
sdk=${IOS_SDK:-${XDG_DATA_HOME:-$HOME/.local/share}/ios-sdk/iPhoneOS26.5.sdk}
minimum=${IPHONEOS_DEPLOYMENT_TARGET:-17.0}
[ -f "$sdk/SDKSettings.json" ] || { echo "no iPhoneOS SDK at $sdk" >&2; exit 1; }

# The interface is the same on every system: it is read from the library
# built for this one.
cargo build --locked -p vk-fast-bridge --features bindings
mkdir -p "$out/swift"
target/debug/bindings generate --library target/debug/libvk_fast_bridge.so \
  --language swift --no-format --out-dir "$out/swift"

export SDKROOT="$sdk"
export IPHONEOS_DEPLOYMENT_TARGET="$minimum"
export CC_aarch64_apple_ios=clang
export CFLAGS_aarch64_apple_ios="--target=arm64-apple-ios$minimum -isysroot $sdk"
export CARGO_TARGET_AARCH64_APPLE_IOS_LINKER=clang
export CARGO_TARGET_AARCH64_APPLE_IOS_RUSTFLAGS="-C link-arg=-fuse-ld=lld -C link-arg=-isysroot -C link-arg=$sdk"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=3
cargo rustc --locked --release --target aarch64-apple-ios -p vk-fast-bridge --lib --crate-type staticlib
# Alone in its folder: the linker would take a shared library beside it.
mkdir -p "$out/lib"
cp target/aarch64-apple-ios/release/libvk_fast_bridge.a "$out/lib/"
