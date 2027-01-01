// swift-tools-version: 6.0
import PackageDescription

// The application itself, built with xtool (scripts/ios-ipa.sh). The bridge's
// Swift side and its library are made by scripts/ios-rust.sh first.

// Without liquid glass, to see on a new phone what an older one shows.
let look: [SwiftSetting] =
    Context.environment["VK_FAST_OLD_LOOK"] == "1" ? [.define("OLD_LOOK")] : []

let package = Package(
    name: "VKFast",
    platforms: [.iOS("17.0")],
    products: [.library(name: "VKFast", targets: ["VKFast"])],
    targets: [
        .target(name: "vk_fast_bridgeFFI"),
        .target(
            name: "VKFast",
            dependencies: ["vk_fast_bridgeFFI"],
            swiftSettings: [.swiftLanguageMode(.v5)] + look,
            linkerSettings: [
                .unsafeFlags(["-L\(Context.packageDirectory)/../target/ios/lib"]),
                .linkedLibrary("vk_fast_bridge"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("AVFAudio"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("Security"),
            ]
        ),
    ]
)
