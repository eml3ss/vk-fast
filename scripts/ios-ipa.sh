#!/bin/sh
# Builds the iOS application (ios/, Swift and UIKit over the Rust core) into
# an IPA on Linux, in the Downloads folder:
#   scripts/ios-ipa.sh [build number]
# With VK_FAST_OLD_LOOK=1 it goes without liquid glass, to see on a new phone
# what one before iOS 26 shows.
# Needs what scripts/ios-rust.sh does, and Swift with xtool (IOS_TOOLCHAIN, by
# default ~/.local/share/ios-toolchain, with its env.sh), the compiled icon
# (IOS_ICON: Assets.car and AppIcon*.png), rcodesign and zip.
set -eu
build=${1:-0}
data=${XDG_DATA_HOME:-$HOME/.local/share}
icon=${IOS_ICON:-$data/ios-sdk/icon}
toolchain=${IOS_TOOLCHAIN:-$data/ios-toolchain}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
out=target/ios
downloads=${IOS_IPA_DIR:-$(xdg-user-dir DOWNLOAD 2>/dev/null || echo "$HOME/Downloads")}

scripts/ios-rust.sh "$out"
mkdir -p ios/Sources/VKFast/Generated ios/Sources/vk_fast_bridgeFFI/include
cp "$out/swift/vk_fast_bridge.swift" ios/Sources/VKFast/Generated/
cp "$out/swift/vk_fast_bridgeFFI.h" ios/Sources/vk_fast_bridgeFFI/include/
cp "$out/swift/vk_fast_bridgeFFI.modulemap" ios/Sources/vk_fast_bridgeFFI/include/module.modulemap

# shellcheck disable=SC1091
. "$toolchain/env.sh"
# SwiftPM does not see that the library changed.
rm -rf ios/xtool/VKFast.app ios/xtool/VKFast.ipa
find ios/.build -name 'VKFast*' -type f -perm -u+x -path '*release*' -delete 2>/dev/null || true
(cd ios && xtool dev build --configuration release)
app="$out/Payload/VKFast.app"
rm -rf "$out/Payload" "$out/ipa.zip"
mkdir -p "$out/Payload"
cp -R ios/xtool/VKFast.app "$app"
cp "$icon/Assets.car" "$icon"/AppIcon*.png "$app/"
# The languages to choose from: LiveContainer goes by these folders.
cp -R ios/Languages/*.lproj "$app/"
if [ "${VK_FAST_OLD_LOOK:-0}" = 1 ]; then
  # They name the application too.
  sed -i 's/= "VK Fast";/= "VK Fast Old";/' "$app"/*.lproj/InfoPlist.strings
fi
python3 -I - "$app/Info.plist" "$version" "$build" "${VK_FAST_OLD_LOOK:-0}" <<'PY'
import plistlib, sys
path, version, build, old = sys.argv[1:]
with open(path, "rb") as file:
    info = plistlib.load(file)
info["CFBundleShortVersionString"] = version
info["CFBundleVersion"] = build
if old == "1":
    # The system draws its own parts as before, too.
    info["UIDesignRequiresCompatibility"] = True
    # It stands beside the usual one.
    info["CFBundleIdentifier"] += ".old"
    info["CFBundleName"] = info["CFBundleDisplayName"] = "VK Fast Old"
with open(path, "wb") as file:
    plistlib.dump(info, file)
PY
rcodesign sign "$app" >/dev/null 2>&1
ipa="$downloads/VK-Fast-$version.ipa"
[ "${VK_FAST_OLD_LOOK:-0}" = 1 ] && ipa="$downloads/VK-Fast-$version-old-look.ipa"
rm -f "$ipa"
(cd "$out" && zip -qry ipa.zip Payload)
mv "$out/ipa.zip" "$ipa"
rm -rf "$out/Payload"
ls -l "$ipa"
