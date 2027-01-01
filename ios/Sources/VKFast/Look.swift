// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What the screens have in common.
enum Look {
    /// VK Fast's blue.
    static let accent = UIColor(red: 0.27, green: 0.53, blue: 0.95, alpha: 1)
    /// That of the system's large titles.
    static let margin: CGFloat = 16

    /// "1 трек, 2 трека, 5 треков".
    static func tracks(_ number: Int) -> String {
        guard isRussian else { return "\(number) \(number == 1 ? "track" : "tracks")" }
        let (last, tens) = (number % 10, number % 100 / 10)
        let word = tens == 1 || last == 0 || last > 4 ? "треков" : last == 1 ? "трек" : "трека"
        return "\(number) \(word)"
    }

    static func time(_ seconds: Double) -> String {
        let whole = Int(max(0, seconds.isFinite ? seconds : 0))
        let (hours, minutes, rest) = (whole / 3600, whole / 60 % 60, whole % 60)
        return hours > 0
            ? String(format: "%d:%02d:%02d", hours, minutes, rest)
            : String(format: "%d:%02d", minutes, rest)
    }
}

extension UIFont {
    static func rounded(_ size: CGFloat, _ weight: UIFont.Weight, style: TextStyle) -> UIFont {
        UIFontMetrics(forTextStyle: style).scaledFont(
            for: .systemFont(ofSize: size, weight: weight), maximumPointSize: size * 1.3)
    }
}

extension UIView {
    func add(_ views: UIView...) {
        for view in views {
            view.translatesAutoresizingMaskIntoConstraints = false
            addSubview(view)
        }
    }

    func fill(_ other: UIView, inset: CGFloat = 0) {
        NSLayoutConstraint.activate([
            leadingAnchor.constraint(equalTo: other.leadingAnchor, constant: inset),
            trailingAnchor.constraint(equalTo: other.trailingAnchor, constant: -inset),
            topAnchor.constraint(equalTo: other.topAnchor, constant: inset),
            bottomAnchor.constraint(equalTo: other.bottomAnchor, constant: -inset),
        ])
    }
}

/// A piece of liquid glass with its own content.
final class Glass: UIVisualEffectView {
    init(style: UIGlassEffect.Style = .regular, tint: UIColor? = nil, interactive: Bool = false) {
        let glass = UIGlassEffect(style: style)
        glass.tintColor = tint
        glass.isInteractive = interactive
        super.init(effect: glass)
        cornerConfiguration = .capsule()
    }

    required init?(coder: NSCoder) { fatalError() }
}

/// The small title of a page whose top needs none: it comes as the page goes up
/// under the bar.
final class BarTitle: UIView {
    /// In a view of its own: the bar fades its title view itself as pages
    /// change.
    private let label = UILabel()

    init() {
        super.init(frame: .zero)
        label.font = .systemFont(ofSize: 17, weight: .semibold)
        label.alpha = 0
        label.accessibilityTraits = .header
        add(label)
        label.fill(self)
    }

    required init?(coder: NSCoder) { fatalError() }

    func set(_ new: String) { label.text = new }

    /// `way`: how far the page has gone up; it shows `from` there on.
    func show(_ way: CGFloat, from start: CGFloat = 8) {
        label.alpha = ((way - start) / 28).clamped(0...1)
    }
}

/// A round glass button that plays, pauses or waits.
final class PlayButton: UIButton {
    enum Sign { case play, pause, loading }

    private let points: CGFloat

    init(points: CGFloat, clear: Bool = true, accent: Bool = false) {
        self.points = points
        super.init(frame: .zero)
        var look: UIButton.Configuration = 
            accent ? .prominentGlass() : clear ? .clearGlass() : .glass()
        look.cornerStyle = .capsule
        look.contentInsets = .zero
        look.preferredSymbolConfigurationForImage = .init(pointSize: points, weight: .semibold)
        configuration = look
        // Setting `sign` here would not call its observer.
        draw()
    }

    required init?(coder: NSCoder) { fatalError() }

    var sign = Sign.play {
        didSet { draw() }
    }

    private func draw() {
        configuration?.showsActivityIndicator = sign == .loading
        configuration?.image =
            sign == .loading
            ? nil : UIImage(systemName: sign == .pause ? "pause.fill" : "play.fill")
        accessibilityLabel =
            sign == .pause ? say("Пауза", "Pause") : say("Слушать", "Play")
    }

    /// Shows the state of the card that plays `id`.
    func follow(_ id: String) {
        let new = Self.sign(of: id)
        if sign != new { sign = new }
    }

    static func sign(of id: String) -> Sign {
        let store = Store.shared
        if let starting = store.starting { return starting == id ? .loading : .play }
        guard store.now.from == id else { return .play }
        return switch store.now.status {
        case .playing: .pause
        case .loading: .loading
        case .nothing, .paused, .failed: .play
        }
    }
}
