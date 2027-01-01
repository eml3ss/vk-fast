// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What the screens have in common.
enum Look {
    /// VK Fast's blue.
    static let accent = UIColor(red: 0.27, green: 0.53, blue: 0.95, alpha: 1)
    static let margin: CGFloat = 20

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

/// A round glass button that plays, pauses or waits.
final class PlayButton: UIButton {
    enum Sign { case play, pause, loading }

    private let points: CGFloat

    init(points: CGFloat, clear: Bool = true) {
        self.points = points
        super.init(frame: .zero)
        var look: UIButton.Configuration = clear ? .clearGlass() : .glass()
        look.cornerStyle = .capsule
        look.contentInsets = .zero
        look.preferredSymbolConfigurationForImage = .init(pointSize: points, weight: .semibold)
        configuration = look
        sign = .play
        accessibilityLabel = say("Слушать", "Play")
    }

    required init?(coder: NSCoder) { fatalError() }

    var sign = Sign.play {
        didSet {
            configuration?.showsActivityIndicator = sign == .loading
            configuration?.image =
                sign == .loading
                ? nil : UIImage(systemName: sign == .pause ? "pause.fill" : "play.fill")
            accessibilityLabel =
                sign == .pause ? say("Пауза", "Pause") : say("Слушать", "Play")
        }
    }

    /// Shows the state of the card that plays `id`.
    @MainActor
    func follow(_ id: String) {
        let store = Store.shared
        if store.starting == id {
            sign = .loading
        } else if store.starting == nil, store.now.from == id {
            switch store.now.status {
            case .playing: sign = .pause
            case .loading: sign = .loading
            case .nothing, .paused, .failed: sign = .play
            }
        } else {
            sign = .play
        }
    }
}
