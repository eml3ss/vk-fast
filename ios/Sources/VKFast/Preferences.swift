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
                cacheLimit: UInt64(cacheLimit) * 1024 * 1024, lyrics: lyricsAsked))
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

    // MARK: Lyrics

    /// All the sources, the most wanted first. One that has come with an
    /// update joins at the end.
    var lyricsOrder: [LyricsSource] {
        get {
            let all = Store.shared.core.lyricsSources()
            let names = saved.stringArray(forKey: "lyrics-order") ?? []
            let kept = names.compactMap { name in all.first { $0.name == name } }
            return kept + all.filter { !kept.contains($0) }
        }
        set { keep(newValue.map(\.name), "lyrics-order") }
    }

    /// Those that are not asked.
    var lyricsOff: Set<LyricsSource> {
        get {
            let names = saved.stringArray(forKey: "lyrics-off") ?? []
            return Set(Store.shared.core.lyricsSources().filter { names.contains($0.name) })
        }
        set { keep(newValue.map(\.name), "lyrics-off") }
    }

    var lyricsAsked: [LyricsSource] {
        let off = lyricsOff
        return lyricsOrder.filter { !off.contains($0) }
    }

    // MARK: Where the music stopped

    var shuffle: Bool {
        get { saved.bool(forKey: "shuffle") }
        set { saved.set(newValue, forKey: "shuffle") }
    }

    private static let repeats: [(Repeat, String)] = [(.off, "off"), (.all, "all"), (.one, "one")]

    var repeats: Repeat {
        get {
            let name = saved.string(forKey: "repeat")
            return Self.repeats.first { $0.1 == name }?.0 ?? .off
        }
        set { saved.set(Self.repeats.first { $0.0 == newValue }?.1, forKey: "repeat") }
    }

    func keepPlace(_ song: String, _ position: Double, of account: Int64) {
        saved.set(["song": song, "position": position] as [String: Any], forKey: "place-\(account)")
    }

    func place(of account: Int64) -> (song: String, position: Double)? {
        guard let kept = saved.dictionary(forKey: "place-\(account)"),
            let song = kept["song"] as? String, let position = kept["position"] as? Double
        else { return nil }
        return (song, position)
    }

    // MARK: Searches

    func searches(of account: Int64) -> [String] {
        saved.stringArray(forKey: "searches-\(account)") ?? []
    }

    func keepSearches(_ new: [String], of account: Int64) {
        if new.isEmpty {
            saved.removeObject(forKey: "searches-\(account)")
        } else {
            saved.set(Array(new.prefix(10)), forKey: "searches-\(account)")
        }
    }

    var accent: Accent {
        get { saved.string(forKey: "accent").flatMap(Accent.init) ?? .blue }
        set { saved.set(newValue.rawValue, forKey: "accent") }
    }

    var look: UIUserInterfaceStyle {
        get { UIUserInterfaceStyle(rawValue: saved.integer(forKey: "look")) ?? .unspecified }
        set { saved.set(newValue.rawValue, forKey: "look") }
    }
}
