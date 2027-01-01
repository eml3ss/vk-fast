// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What the listener chose, kept on the phone.
@MainActor
final class Preferences {
    static let shared = Preferences()

    private let saved = UserDefaults.standard

    private func keep(_ value: Any?, _ key: String) {
        saved.set(value, forKey: key)
        apply()
    }

    /// Puts it to work: at the start, and after every change.
    func apply() {
        Store.shared.core.setSettings(
            settings: Settings(
                quality: quality, evenLoudness: evenLoudness,
                equalizer: equalizerOn ? gains : nil,
                cacheLimit: UInt64(cacheLimit) * 1024 * 1024))
    }

    static let qualities: [(SoundQuality, String)] = [
        (.lossless, "lossless"), (.high, "high"), (.medium, "medium"), (.low, "low"),
    ]

    var quality: SoundQuality {
        get {
            let name = saved.string(forKey: "quality")
            return Self.qualities.first { $0.1 == name }?.0 ?? .medium
        }
        set { keep(Self.qualities.first { $0.0 == newValue }?.1, "quality") }
    }

    var evenLoudness: Bool {
        get { saved.bool(forKey: "even-loudness") }
        set { keep(newValue, "even-loudness") }
    }

    var equalizerOn: Bool {
        get { saved.bool(forKey: "equalizer-on") }
        set { keep(newValue, "equalizer-on") }
    }

    var gains: [Float] {
        get {
            let found = saved.array(forKey: "equalizer")?.compactMap { ($0 as? NSNumber)?.floatValue }
            let count = Store.shared.core.equalizerBands().count
            return found?.count == count ? found! : Array(repeating: 0, count: count)
        }
        set { keep(newValue.map { NSNumber(value: $0) }, "equalizer") }
    }

    /// In mebibytes.
    static let cacheLimits = [512, 1024, 2048, 5120, 10240, 20480]

    var cacheLimit: Int {
        get {
            let found = saved.integer(forKey: "cache-limit")
            return Self.cacheLimits.contains(found) ? found : 1024
        }
        set { keep(newValue, "cache-limit") }
    }

    var look: UIUserInterfaceStyle {
        get { UIUserInterfaceStyle(rawValue: saved.integer(forKey: "look")) ?? .unspecified }
        set { saved.set(newValue.rawValue, forKey: "look") }
    }
}
