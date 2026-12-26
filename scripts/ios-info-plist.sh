#!/bin/sh
# Prints VK Fast's iOS Info.plist (docs/ios.md), for scripts/ios-bundle.sh and
# scripts/ios-ipa-linux.sh alike. The icon keys are what actool writes for
# the AppIcon set those scripts ship.
#   scripts/ios-info-plist.sh <version> <build> <iphoneos|iphonesimulator> <SDK version> <minimum iOS>
set -eu
version=$1
build=$2
sdk=$3
sdk_version=$4
minimum=$5
case $sdk in
  iphoneos) platform=iPhoneOS ;;
  iphonesimulator) platform=iPhoneSimulator ;;
  *) echo "unknown SDK $sdk" >&2; exit 1 ;;
esac
cat <<PLIST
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
  <key>CFBundleIcons</key><dict>
    <key>CFBundlePrimaryIcon</key><dict>
      <key>CFBundleIconFiles</key><array><string>AppIcon60x60</string></array>
      <key>CFBundleIconName</key><string>AppIcon</string>
    </dict>
  </dict>
  <key>CFBundleIcons~ipad</key><dict>
    <key>CFBundlePrimaryIcon</key><dict>
      <key>CFBundleIconFiles</key><array><string>AppIcon60x60</string><string>AppIcon76x76</string></array>
      <key>CFBundleIconName</key><string>AppIcon</string>
    </dict>
  </dict>
  <key>UIBackgroundModes</key><array><string>audio</string></array>
  <key>UIFileSharingEnabled</key><true/>
  <key>LSSupportsOpeningDocumentsInPlace</key><true/>
</dict></plist>
PLIST
