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

/// The title in the bar. A `large` one stands at the left, level with the photo
/// of the account, and flies to the middle, growing small, as the page goes up.
/// Another one is not there until then.
final class BarTitle: UIView {
    private static let small: CGFloat = 17
    private static let full: CGFloat = 30

    /// In a view of its own: the bar fades its title view itself as pages
    /// change.
    private let label = UILabel()
    private let large: Bool
    private var gone: CGFloat = 0
    /// The left end and the middle of the bar, seen from here.
    private var ends: (left: CGFloat, middle: CGFloat)?

    init(large: Bool = false) {
        self.large = large
        super.init(frame: .zero)
        label.font = .systemFont(
            ofSize: large ? Self.full : Self.small, weight: large ? .bold : .semibold)
        label.alpha = large ? 1 : 0
        label.accessibilityTraits = .header
        if large {
            addSubview(label)
        } else {
            add(label)
            label.fill(self)
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    /// All the room there is beside the buttons.
    override var intrinsicContentSize: CGSize {
        large
            ? CGSize(width: UIView.layoutFittingExpandedSize.width, height: 44)
            : label.intrinsicContentSize
    }

    func set(_ new: String) {
        label.text = new
        invalidateIntrinsicContentSize()
        setNeedsLayout()
    }

    /// `way`: how far the page has gone up; a small one shows `from` there on.
    func show(_ way: CGFloat, from start: CGFloat = 8) {
        guard large else {
            label.alpha = ((way - start) / 28).clamped(0...1)
            return
        }
        let part = (way / 52).clamped(0...1)
        let new = part * part * (3 - 2 * part)
        guard new != gone else { return }
        gone = new
        place()
    }

    override var bounds: CGRect {
        didSet { if bounds.width != oldValue.width { ends = nil } }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if large { place() }
    }

    private func place() {
        // Measured once for a width: while pages change the bar moves it.
        if ends == nil {
            var above = superview
            while let view = above, !(view is UINavigationBar) { above = view.superview }
            guard let bar = above, bar.bounds.width > 0 else { return }
            ends = (
                convert(CGPoint(x: Look.margin, y: 0), from: bar).x,
                convert(CGPoint(x: bar.bounds.midX, y: 0), from: bar).x
            )
        }
        guard let ends else { return }
        let size = label.intrinsicContentSize
        let scale = 1 + (Self.small / Self.full - 1) * gone
        label.bounds = CGRect(origin: .zero, size: size)
        let left = ends.left + size.width / 2
        label.center = CGPoint(x: left + (ends.middle - left) * gone, y: bounds.midY)
        label.transform = .init(scaleX: scale, y: scale)
    }
}

/// A light blur under the whole bar, for its title to read over the page, with
/// no edge where it ends. The system's own reaches no lower than the clock.
final class TopVeil: UIView {
    /// How far the page goes up before it comes.
    var start: CGFloat = 0
    private let blur = UIVisualEffectView(effect: UIBlurEffect(style: .systemUltraThinMaterial))
    private let ground = UIView()
    private let shapes = [FadeDown(), FadeDown()]
    private var watching: NSKeyValueObservation?

    init(over scroll: UIScrollView) {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        layer.zPosition = 100
        ground.backgroundColor = .systemBackground
        ground.alpha = 0.45
        for (view, shape) in zip([blur, ground], shapes) {
            addSubview(view)
            view.mask = shape
        }
        scroll.topEdgeEffect.isHidden = true
        scroll.addSubview(self)
        watching = scroll.observe(\.contentOffset) { [weak self] scroll, _ in
            MainActor.assumeIsolated { self?.lay(in: scroll) }
        }
        lay(in: scroll)
    }

    required init?(coder: NSCoder) { fatalError() }

    private func lay(in scroll: UIScrollView) {
        let inset = scroll.adjustedContentInset.top
        let strength = ((scroll.contentOffset.y + inset - start) / 24).clamped(0...1)
        isHidden = strength == 0
        guard strength > 0 else { return }
        let size = CGSize(width: scroll.bounds.width, height: inset + 18)
        frame = CGRect(origin: CGPoint(x: 0, y: scroll.contentOffset.y), size: size)
        for (view, shape) in zip([blur, ground], shapes) {
            view.frame = CGRect(origin: .zero, size: size)
            shape.frame = view.bounds
            // Fainter itself, a blur would stop being one.
            shape.alpha = strength
        }
    }
}

/// Whole at the top, gone at the bottom.
private final class FadeDown: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    override init(frame: CGRect) {
        super.init(frame: frame)
        guard let layer = layer as? CAGradientLayer else { return }
        let steps = (0...10).map { CGFloat($0) / 10 }
        layer.locations = [0] + steps.map { NSNumber(value: 0.62 + 0.38 * $0) }
        layer.colors =
            [UIColor.black.cgColor]
            + steps.map { step in
                let left = 1 - step
                return UIColor.black.withAlphaComponent(left * left * (3 - 2 * left)).cgColor
            }
    }

    required init?(coder: NSCoder) { fatalError() }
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
