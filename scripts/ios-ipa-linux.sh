#!/bin/sh
# Builds the test IPA on Linux, the same one .github/workflows/ios.yml builds
# on macOS (docs/ios.md), without waiting for GitHub, into the Downloads
# folder (IOS_IPA_DIR, by default xdg-user-dir DOWNLOAD):
#   scripts/ios-ipa-linux.sh [build number]
# Needs the iPhoneOS SDK taken out of Xcode (IOS_SDK, by default
# ~/.local/share/ios-sdk/iPhoneOS26.5.sdk), the icon actool compiled once for
# the workflow's IPA (IOS_ICON: Assets.car and AppIcon*.png), clang, ld64.lld
# (lld), rcodesign (cargo install apple-codesign) and zip.
set -eu
build=${1:-0}
base=${XDG_DATA_HOME:-$HOME/.local/share}/ios-sdk
sdk=${IOS_SDK:-$base/iPhoneOS26.5.sdk}
icon=${IOS_ICON:-$base/icon}
minimum=${IPHONEOS_DEPLOYMENT_TARGET:-15.0}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
sdk_version=$(sed -n 's/.*"Version": *"\([0-9.]*\)".*/\1/p' "$sdk/SDKSettings.json" | head -n 1)
[ -n "$sdk_version" ] || { echo "no iPhoneOS SDK at $sdk" >&2; exit 1; }

# clang links with lld, which writes the SDK version from the sysroot's
# SDKSettings.json into the binary (UIKit decides by it whether the app gets
# the current design, as vtool does on macOS).
export SDKROOT="$sdk"
export IPHONEOS_DEPLOYMENT_TARGET="$minimum"
export CC_aarch64_apple_ios=clang
export CFLAGS_aarch64_apple_ios="--target=arm64-apple-ios$minimum -isysroot $sdk"
export CARGO_TARGET_AARCH64_APPLE_IOS_LINKER=clang
export CARGO_TARGET_AARCH64_APPLE_IOS_RUSTFLAGS="-C link-arg=-fuse-ld=lld -C link-arg=-isysroot -C link-arg=$sdk"
cargo build --locked --release --target aarch64-apple-ios --bin vk-fast

out=target/ios
app="$out/Payload/VK Fast.app"
rm -rf "$out/Payload"
mkdir -p "$app"
cp target/aarch64-apple-ios/release/vk-fast "$app/vk-fast"
cp "$icon/Assets.car" "$icon"/AppIcon*.png "$app/"
scripts/ios-info-plist.sh "$version" "$build" iphoneos "$sdk_version" "$minimum" > "$app/Info.plist"
rcodesign sign "$app" >/dev/null 2>&1
downloads=${IOS_IPA_DIR:-$(xdg-user-dir DOWNLOAD 2>/dev/null || echo "$HOME/Downloads")}
ipa="$downloads/VK-Fast-$version-ios.ipa"
rm -f "$ipa" "$out/ipa.zip"
(cd "$out" && zip -qry ipa.zip Payload)
mv "$out/ipa.zip" "$ipa"
rm -rf "$out/Payload"
ls -l "$ipa"
