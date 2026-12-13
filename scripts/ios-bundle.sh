#!/bin/sh
# Builds `VK Fast.app` for iOS from a compiled binary (docs/ios.md).
#   scripts/ios-bundle.sh <binary> <output .app> <iphoneos|iphonesimulator> <build number>
# Needs Xcode: actool for the icon, vtool, PlistBuddy, codesign.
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

cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>vk-fast</string>
  <key>CFBundleIdentifier</key><string>io.github.eml3ss.VkFast</string>
  <key>CFBundleName</key><string>VK Fast</string>
  <key>CFBundleDisplayName</key><string>VK Fast</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$build</string>
  <key>CFBundleSupportedPlatforms</key><array><string>$platform</string></array>
  <key>DTPlatformName</key><string>$sdk</string>
  <key>DTSDKName</key><string>$sdk$sdk_version</string>
  <key>DTPlatformVersion</key><string>$sdk_version</string>
  <key>MinimumOSVersion</key><string>$minimum</string>
  <key>LSRequiresIPhoneOS</key><true/>
  <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
  <key>UIRequiredDeviceCapabilities</key><array><string>arm64</string></array>
  <key>UILaunchScreen</key><dict/>
  <key>CADisableMinimumFrameDurationOnPhone</key><true/>
  <key>UIApplicationSupportsIndirectInputEvents</key><true/>
  <key>UISupportedInterfaceOrientations</key><array>
    <string>UIInterfaceOrientationPortrait</string>
    <string>UIInterfaceOrientationLandscapeLeft</string>
    <string>UIInterfaceOrientationLandscapeRight</string>
  </array>
  <key>UISupportedInterfaceOrientations~ipad</key><array>
    <string>UIInterfaceOrientationPortrait</string>
    <string>UIInterfaceOrientationPortraitUpsideDown</string>
    <string>UIInterfaceOrientationLandscapeLeft</string>
    <string>UIInterfaceOrientationLandscapeRight</string>
  </array>
  <key>UIBackgroundModes</key><array><string>audio</string></array>
  <key>UIFileSharingEnabled</key><true/>
  <key>LSSupportsOpeningDocumentsInPlace</key><true/>
</dict></plist>
PLIST
/usr/libexec/PlistBuddy -c "Merge $work/icon-info.plist" "$app/Info.plist"
plutil -lint "$app/Info.plist"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"
rm -rf "$work"
