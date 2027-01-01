// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What the screens have in common.
enum Look {
    /// VK Fast's blue.
    static let blue = UIColor(red: 0.27, green: 0.53, blue: 0.95, alpha: 1)
    /// The colour chosen in the settings. A layer's has to be resolved.
    static let accent = UIColor { traits in
        traits.accent.color.resolvedColor(with: traits)
    }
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

/// A small glass button exactly as long as its words: left to itself the
/// system makes one much longer.
final class Pill: UIButton {
    static let height: CGFloat = 34
    private static let side: CGFloat = 13
    private static let gap: CGFloat = 5
    private static let font = UIFont.rounded(14.5, .medium, style: .subheadline)
    private static let sign = UIImage.SymbolConfiguration(pointSize: 12.5, weight: .semibold)

    private var room: CGFloat = 0

    /// `clear`: over a photo, with white words.
    convenience init(clear: Bool) {
        self.init(configuration: clear ? .clearGlass() : .glass())
        if clear { configuration?.baseForegroundColor = .white }
        for axis in [NSLayoutConstraint.Axis.horizontal, .vertical] {
            setContentHuggingPriority(.required, for: axis)
            setContentCompressionResistancePriority(.required, for: axis)
        }
    }

    override var intrinsicContentSize: CGSize { CGSize(width: room, height: Self.height) }

    /// One of a row to choose from.
    func show(chip title: String, on: Bool) {
        var look: UIButton.Configuration = on ? .prominentGlass() : .glass()
        look.baseForegroundColor = on ? .white : .label
        configuration = look
        accessibilityTraits = on ? [.button, .selected] : .button
        show(title, nil)
    }

    func show(_ title: String, _ symbol: String?, waits: Bool = false) {
        let image = symbol.flatMap { UIImage(systemName: $0, withConfiguration: Self.sign) }
        var look = configuration ?? .glass()
        look.title = title
        look.image = waits ? nil : image
        look.showsActivityIndicator = waits
        look.cornerStyle = .capsule
        look.imagePadding = Self.gap
        look.contentInsets = .init(top: 0, leading: 0, bottom: 0, trailing: 0)
        look.titleLineBreakMode = .byTruncatingTail
        look.titleTextAttributesTransformer = .init { old in
            var new = old
            new.font = Self.font
            return new
        }
        configuration = look
        let words = (title as NSString).size(withAttributes: [.font: Self.font]).width
        let sign = waits ? 20 : image?.size.width ?? 0
        room = (words + (sign > 0 ? sign + Self.gap : 0) + 2 * Self.side).rounded(.up) + 1
        invalidateIntrinsicContentSize()
    }
}

/// The small title of a page that names/// The small title of a page that names itself further down: it comes as the
/// page goes up under the bar.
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
    func show(_ way: CGFloat, from start: CGFloat) {
        label.alpha = ((way - start) / 28).clamped(0...1)
    }
}

extension UIScrollView {
    /// Under the clock: where the bar's row of buttons begins.
    fileprivate var clock: CGFloat {
        window?.safeAreaInsets.top ?? max(0, adjustedContentInset.top - 44)
    }
}

/// The title of a tab: large at the left, level with the photo of the account,
/// it flies to the middle of the bar, growing small, as the page goes up. It
/// lies on the page under the clear bar: the bar itself has no such title.
final class FlyingTitle: UILabel {
    private static let small: CGFloat = 17
    private static let full: CGFloat = 30

    private weak var scroll: UIScrollView?
    /// The photo it stands level with.
    private weak var photo: UIView?
    /// The middle of the photo on the screen, once it is there.
    private var level: CGFloat?
    private var watching: NSKeyValueObservation?

    init(_ text: String, over scroll: UIScrollView, beside photo: UIView?) {
        self.scroll = scroll
        self.photo = photo
        super.init(frame: .zero)
        self.text = text
        font = .systemFont(ofSize: Self.full, weight: .bold)
        textColor = .label
        layer.zPosition = 101
        accessibilityTraits = .header
        bounds.size = intrinsicContentSize
        scroll.addSubview(self)
        watching = scroll.observe(\.contentOffset) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.lay() }
        }
        lay()
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Also when the page is laid out: the photo may have come only now.
    func lay() {
        guard let scroll, scroll.bounds.width > 0 else { return }
        if let photo, let window = photo.window, window === scroll.window {
            let middle = photo.convert(
                CGPoint(x: photo.bounds.midX, y: photo.bounds.midY), to: window)
            // Only in its own place: the bar moves it as pages change.
            if (scroll.clock...scroll.clock + 60).contains(middle.y) { level = middle.y }
        }
        let way = scroll.contentOffset.y + scroll.adjustedContentInset.top
        let part = (way / 52).clamped(0...1)
        let gone = part * part * (3 - 2 * part)
        let scale = 1 + (Self.small / Self.full - 1) * gone
        let left = Look.margin + bounds.width / 2
        transform = .init(scaleX: scale, y: scale)
        center = CGPoint(
            x: left + (scroll.bounds.width / 2 - left) * gone,
            y: scroll.contentOffset.y + (level ?? scroll.clock + 22))
    }
}

/// Hardly a blur under the row of the title, for it to read over the page:
/// strongest at the clock and gone below the title.
final class TopVeil: UIView {
    /// How far the page goes up before it comes.
    var start: CGFloat = 0
    /// How far below the clock it reaches: under the row of the title.
    var room: CGFloat = 52
    private let blur = FaintBlur()
    private let ground = UIView()
    private let shapes = [FadeDown(), FadeDown()]
    private var watching: NSKeyValueObservation?

    init(over scroll: UIScrollView) {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        layer.zPosition = 100
        ground.backgroundColor = .systemBackground
        ground.alpha = 0.6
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
        let way = scroll.contentOffset.y + scroll.adjustedContentInset.top
        let strength = ((way - start) / 24).clamped(0...1)
        isHidden = strength == 0
        guard strength > 0 else { return }
        // The row of the title, whatever else the bar holds under it.
        let size = CGSize(width: scroll.bounds.width, height: scroll.clock + room)
        frame = CGRect(origin: CGPoint(x: 0, y: scroll.contentOffset.y), size: size)
        for (view, shape) in zip([blur, ground], shapes) {
            view.frame = CGRect(origin: .zero, size: size)
            shape.frame = view.bounds
            // Fainter itself, a blur would stop being one.
            shape.alpha = strength
        }
    }
}

/// The system has no weak blur: this one is stopped on its way to a whole one.
final class FaintBlur: UIVisualEffectView {
    private let part: CGFloat
    private var way: UIViewPropertyAnimator?

    /// `part` of a whole one.
    init(part: CGFloat = 0.16) {
        self.part = part
        super.init(effect: nil)
        // In the background the system finishes what was stopped.
        NotificationCenter.default.addObserver(
            self, selector: #selector(begin),
            name: UIApplication.willEnterForegroundNotification, object: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func willMove(toWindow new: UIWindow?) {
        super.willMove(toWindow: new)
        // One let go while it is stopped would end the application.
        if new == nil { end() }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        begin()
    }

    @objc private func begin() {
        end()
        guard window != nil else { return }
        let way = UIViewPropertyAnimator(duration: 1, curve: .linear) { [weak self] in
            self?.effect = UIBlurEffect(style: .regular)
        }
        way.pausesOnCompletion = true
        way.fractionComplete = part
        self.way = way
    }

    private func end() {
        way?.stopAnimation(true)
        way = nil
        effect = nil
    }
}

/// Whole at the top, gone at the bottom.
private final class FadeDown: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    override init(frame: CGRect) {
        super.init(frame: frame)
        guard let layer = layer as? CAGradientLayer else { return }
        let steps = (0...10).map { CGFloat($0) / 10 }
        layer.locations = [0] + steps.map { NSNumber(value: 0.6 + 0.4 * $0) }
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
