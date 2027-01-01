// SPDX-License-Identifier: GPL-3.0-only
import UIKit

// What the system does by itself from iOS 26 on, and what stands in its place
// before. The screens ask for it here and do not look at the version.

enum Era {
    /// Liquid glass may be used where the system has it. A build of its own
    /// (`VK_FAST_OLD_LOOK=1 scripts/ios-ipa.sh`) goes without, to see on a new
    /// phone what an older one shows.
    #if OLD_LOOK
        static let glass = false
    #else
        static let glass = true
    #endif

    /// Whether it is used: for places and sizes that go by it.
    static var hasGlass: Bool {
        if #available(iOS 26.0, *) { return glass }
        return false
    }
}

/// A piece of liquid glass with its own content; a blur before iOS 26.
final class Glass: UIVisualEffectView {
    private let interactive: Bool
    /// None: a capsule.
    private var radius: CGFloat?

    init(interactive: Bool = false) {
        self.interactive = interactive
        super.init(effect: nil)
        tint(nil)
        if #available(iOS 26.0, *), Era.glass {
            cornerConfiguration = .capsule()
        } else {
            clipsToBounds = true
            layer.cornerCurve = .continuous
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    func tint(_ color: UIColor?) {
        if #available(iOS 26.0, *), Era.glass {
            let glass = UIGlassEffect(style: .regular)
            glass.tintColor = color
            glass.isInteractive = interactive
            effect = glass
        } else {
            if effect == nil { effect = UIBlurEffect(style: .systemThinMaterial) }
            contentView.backgroundColor = color
        }
    }

    func round(_ new: CGFloat) {
        radius = new
        if #available(iOS 26.0, *), Era.glass {
            cornerConfiguration = .corners(radius: .fixed(new))
        } else {
            setNeedsLayout()
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if #available(iOS 26.0, *), Era.glass { return }
        layer.cornerRadius = radius ?? bounds.height / 2
    }
}

extension UIButton.Configuration {
    /// A glass button.
    static func pane() -> Self {
        if #available(iOS 26.0, *), Era.glass { return .glass() }
        return blurred(.systemThinMaterial, .label)
    }

    /// One over a picture.
    static func clearPane() -> Self {
        if #available(iOS 26.0, *), Era.glass { return .clearGlass() }
        return blurred(.systemUltraThinMaterialDark, .white)
    }

    /// One of the player: a bare sign where there is no glass.
    static func playerPane() -> Self {
        if #available(iOS 26.0, *), Era.glass { return .clearGlass() }
        return plain()
    }

    /// One in the accent.
    static func accentPane() -> Self {
        if #available(iOS 26.0, *), Era.glass { return .prominentGlass() }
        var look = filled()
        look.cornerStyle = .capsule
        return look
    }

    private static func blurred(_ style: UIBlurEffect.Style, _ color: UIColor) -> Self {
        var look = plain()
        look.background.visualEffect = UIBlurEffect(style: style)
        look.baseForegroundColor = color
        look.cornerStyle = .capsule
        return look
    }
}

extension UIScrollView {
    /// The page has a veil of its own in place of the system's.
    func hideTopEdge() {
        if #available(iOS 26.0, *) { topEdgeEffect.isHidden = true }
    }
}

extension UIViewController {
    /// Nothing under the title but the page and its veil, as on iOS 26.
    func clearBar() {
        if #available(iOS 26.0, *), Era.glass { return }
        let look = UINavigationBarAppearance()
        look.configureWithTransparentBackground()
        navigationItem.standardAppearance = look
        navigationItem.scrollEdgeAppearance = look
        navigationItem.compactAppearance = look
    }

    /// Of a sheet: its own glass, or a plain ground where it has none.
    static var sheetGround: UIColor {
        if #available(iOS 26.0, *), Era.glass { return .clear }
        return .secondarySystemBackground
    }

    /// The page grows out of the cover it is opened by, and goes back into it.
    func grow(from cover: @escaping () -> UIView?) {
        if #available(iOS 18.0, *) { preferredTransition = .zoom { _ in cover() } }
    }

    /// The title of the page with a smaller line under it.
    func show(subtitle: String) {
        if #available(iOS 26.0, *), Era.glass {
            navigationItem.subtitle = subtitle
            return
        }
        let (name, about) = (UILabel(), UILabel())
        name.text = navigationItem.title ?? title
        name.font = .systemFont(ofSize: 16, weight: .semibold)
        about.text = subtitle
        about.font = .systemFont(ofSize: 12)
        about.textColor = .secondaryLabel
        about.isHidden = subtitle.isEmpty
        let both = UIStackView(arrangedSubviews: [name, about])
        both.axis = .vertical
        both.alignment = .center
        navigationItem.titleView = both
    }
}

/// How far the song has come: a bar with no thumb, moved by a finger anywhere
/// on it and by as much as the finger moves.
final class SeekBar: UISlider {
    private static let thick: CGFloat = 6

    private var held: (value: Float, x: CGFloat)?
    /// The bar before iOS 26: the system's own ends square and, without a
    /// thumb, is as low as it is thick.
    private let rail = UIView()
    private let fill = UIView()

    override init(frame: CGRect) {
        super.init(frame: frame)
        if #available(iOS 26.0, *), Era.glass {
            sliderStyle = .thumbless
            minimumTrackTintColor = .white
            maximumTrackTintColor = .white.withAlphaComponent(0.25)
            return
        }
        setThumbImage(UIImage(), for: .normal)
        setMinimumTrackImage(UIImage(), for: .normal)
        setMaximumTrackImage(UIImage(), for: .normal)
        rail.backgroundColor = .white.withAlphaComponent(0.25)
        fill.backgroundColor = .white
        rail.clipsToBounds = true
        rail.isUserInteractionEnabled = false
        for part in [rail, fill] { part.layer.cornerRadius = Self.thick / 2 }
        rail.addSubview(fill)
        addSubview(rail)
    }

    required init?(coder: NSCoder) { fatalError() }

    override var intrinsicContentSize: CGSize {
        let own = super.intrinsicContentSize
        return Era.hasGlass ? own : CGSize(width: own.width, height: 26)
    }

    override var value: Float { didSet { lay() } }
    override var maximumValue: Float { didSet { lay() } }

    override func layoutSubviews() {
        super.layoutSubviews()
        lay()
    }

    private func lay() {
        guard !Era.hasGlass else { return }
        let whole = CGSize(width: bounds.width, height: Self.thick)
        let way = max(maximumValue - minimumValue, .ulpOfOne)
        let part = CGFloat((value - minimumValue) / way).clamped(0...1)
        rail.frame = CGRect(origin: CGPoint(x: 0, y: bounds.midY - Self.thick / 2), size: whole)
        // All of it, drawn in from the left: its end stays round.
        fill.frame = CGRect(origin: CGPoint(x: whole.width * (part - 1), y: 0), size: whole)
    }

    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        if Era.hasGlass { return super.point(inside: point, with: event) }
        return bounds.insetBy(dx: -8, dy: -9).contains(point)
    }

    // Before iOS 26 only the thumb can be taken, and there is none.

    override func beginTracking(_ touch: UITouch, with event: UIEvent?) -> Bool {
        if #available(iOS 26.0, *), Era.glass { return super.beginTracking(touch, with: event) }
        held = (value, touch.location(in: self).x)
        return true
    }

    override func continueTracking(_ touch: UITouch, with event: UIEvent?) -> Bool {
        guard let held else { return super.continueTracking(touch, with: event) }
        let way = (touch.location(in: self).x - held.x) / max(bounds.width, 1)
        value = held.value + Float(way) * (maximumValue - minimumValue)
        sendActions(for: .valueChanged)
        return true
    }

    override func endTracking(_ touch: UITouch?, with event: UIEvent?) {
        if held == nil { super.endTracking(touch, with: event) }
        held = nil
    }

    override func cancelTracking(with event: UIEvent?) {
        if held == nil { super.cancelTracking(with: event) }
        held = nil
    }
}
