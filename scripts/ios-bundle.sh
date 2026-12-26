#!/bin/sh
# Builds `VK Fast.app` for iOS from a compiled binary (docs/ios.md).
#   scripts/ios-bundle.sh <binary> <output .app> <iphoneos|iphonesimulator> <build number>
# Needs Xcode: actool for the icon, vtool, plutil, codesign. On Linux,
# scripts/ios-ipa-linux.sh builds the same IPA.
set -eu
binary=$1
app=$2
sdk=$3
build=$4
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
minimum=${IPHONEOS_DEPLOYMENT_TARGET:-15.0}
sdk_version=$(xcrun --sdk "$sdk" --show-sdk-version)
case $sdk in
  iphoneos) platform=iPhoneOS vtool_platform=ios ;;
  iphonesimulator) platform=iPhoneSimulator vtool_platform=iossim ;;
  *) echo "unknown SDK $sdk" >&2; exit 1 ;;
esac
work=$(mktemp -d)
rm -rf "$app"
mkdir -p "$app"

# rustc records the deployment target as the SDK version too; UIKit decides
# by the SDK version whether the app gets the current design (Liquid Glass on
# iOS 26), so the binary says which SDK it was really built with.
xcrun vtool -set-build-version "$vtool_platform" "$minimum" "$sdk_version" -replace \
  -output "$app/vk-fast" "$binary"
xcrun vtool -show-build "$app/vk-fast"

# The icon: the macOS artwork filling the whole square, which iOS shapes
# itself (assets/vk-fast-icon-ios.png), compiled into Assets.car.
icons="$work/Assets.xcassets/AppIcon.appiconset"
mkdir -p "$icons"
cp assets/vk-fast-icon-ios.png "$icons/icon-1024.png"
cat > "$icons/Contents.json" <<'JSON'
{
  "images": [
    { "filename": "icon-1024.png", "idiom": "universal", "platform": "ios", "size": "1024x1024" }
  ],
  "info": { "author": "xcode", "version": 1 }
}
JSON
printf '{ "info": { "author": "xcode", "version": 1 } }\n' > "$work/Assets.xcassets/Contents.json"
xcrun actool "$work/Assets.xcassets" --compile "$app" --platform "$sdk" \
  --minimum-deployment-target "$minimum" \
  --target-device iphone --target-device ipad --app-icon AppIcon \
  --output-partial-info-plist "$work/icon-info.plist" >/dev/null

scripts/ios-info-plist.sh "$version" "$build" "$sdk" "$sdk_version" "$minimum" > "$app/Info.plist"
plutil -lint "$app/Info.plist"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"
rm -rf "$work"
