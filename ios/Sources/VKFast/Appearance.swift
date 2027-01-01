// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// The colour of what is chosen and what plays. The names are kept on the
/// phone: they do not change.
enum Accent: String, CaseIterable {
    case blue, cyan, indigo, purple, pink, red, orange, green, gray

    var color: UIColor {
        switch self {
        case .blue: Look.blue
        case .cyan: .systemTeal
        case .indigo: .systemIndigo
        case .purple: .systemPurple
        case .pink: .systemPink
        case .red: .systemRed
        case .orange: .systemOrange
        case .green: .systemGreen
        case .gray: .systemGray
        }
    }

    var name: String {
        switch self {
        case .blue: say("Синий", "Blue")
        case .cyan: say("Бирюзовый", "Teal")
        case .indigo: say("Индиго", "Indigo")
        case .purple: say("Фиолетовый", "Purple")
        case .pink: say("Розовый", "Pink")
        case .red: say("Красный", "Red")
        case .orange: say("Оранжевый", "Orange")
        case .green: say("Зелёный", "Green")
        case .gray: say("Серый", "Gray")
        }
    }
}

/// The accent goes down the views as light and dark do: everything in
/// `Look.accent` takes the new colour by itself.
struct AccentTrait: UITraitDefinition {
    static let defaultValue = Accent.blue
    static let affectsColorAppearance = true
    static let name = "Accent"
    static let identifier = "com.emless.vkfast.accent"
}

extension UITraitCollection {
    var accent: Accent { self[AccentTrait.self] }
}

extension UIMutableTraits {
    var accent: Accent {
        get { self[AccentTrait.self] }
        set { self[AccentTrait.self] = newValue }
    }
}

final class AppearanceController: CellsController {
    static let looks: [(UIUserInterfaceStyle, String)] = [
        (.unspecified, say("Автоматически", "Automatic")), (.light, say("Светлая", "Light")),
        (.dark, say("Тёмная", "Dark")),
    ]

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Оформление", "Appearance")
        let looks = LooksCell()
        looks.choose = { [weak self] look in
            Preferences.shared.look = look
            self?.change { $0.overrideUserInterfaceStyle = look }
        }
        let accents = AccentsCell()
        accents.choose = { [weak self] accent in
            Preferences.shared.accent = accent
            self?.change { $0.traitOverrides.accent = accent }
        }
        parts = [
            Part(
                title: say("Тема", "Theme"),
                note: say(
                    "В автоматическом режиме приложение темнеет и светлеет вместе с айфоном.",
                    "In automatic mode the app turns dark and light along with the phone."),
                cells: [looks]),
            Part(
                title: say("Цвет акцента", "Accent color"),
                note: say(
                    "Этим цветом горит всё, что включено, выбрано или играет. VK Микс и обложки не перекрашиваются.",
                    "Whatever is on, chosen or playing lights up in it. VK Mix and covers are not repainted."
                ),
                cells: [accents]),
        ]
    }

    private func change(_ act: @escaping (UIWindow) -> Void) {
        UISelectionFeedbackGenerator().selectionChanged()
        guard let window = view.window else { return }
        UIView.transition(
            with: window, duration: 0.3,
            options: [.transitionCrossDissolve, .allowUserInteraction]
        ) { act(window) }
    }
}

// MARK: Themes

private final class LooksCell: UITableViewCell {
    var choose: ((UIUserInterfaceStyle) -> Void)?

    private let cards = AppearanceController.looks.map { LookCard($0.0, $0.1) }

    init() {
        super.init(style: .default, reuseIdentifier: nil)
        selectionStyle = .none
        let row = UIStackView(arrangedSubviews: cards)
        row.distribution = .fillEqually
        contentView.add(row)
        NSLayoutConstraint.activate([
            row.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 22),
            row.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -18),
            row.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 12),
            row.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -12),
        ])
        for card in cards {
            card.addAction(
                UIAction { [weak self, weak card] _ in
                    guard let self, let card, !card.isSelected else { return }
                    self.show(card.look)
                    self.choose?(card.look)
                }, for: .touchUpInside)
        }
        show(Preferences.shared.look)
    }

    required init?(coder: NSCoder) { fatalError() }

    private func show(_ look: UIUserInterfaceStyle) {
        for card in cards { card.isSelected = card.look == look }
    }
}

/// A theme to choose: a small screen in it, its name and a mark.
private final class LookCard: UIControl {
    let look: UIUserInterfaceStyle

    private static let size = CGSize(width: 78, height: 150)
    private let screen = UIView()
    private let mark = UIImageView()

    init(_ look: UIUserInterfaceStyle, _ title: String) {
        self.look = look
        super.init(frame: .zero)
        screen.layer.cornerRadius = 13
        screen.layer.cornerCurve = .continuous
        screen.clipsToBounds = true
        let whole = CGRect(origin: .zero, size: Self.size)
        if look == .unspecified {
            // Light to the left, dark to the right.
            for (style, x) in [(UIUserInterfaceStyle.light, 0), (.dark, whole.midX)] {
                let half = UIView(
                    frame: CGRect(x: x, y: 0, width: whole.width / 2, height: whole.height))
                half.clipsToBounds = true
                let small = SmallScreen(style, size: Self.size)
                small.frame.origin.x = -x
                half.addSubview(small)
                screen.addSubview(half)
            }
        } else {
            screen.addSubview(SmallScreen(look, size: Self.size))
        }
        let name = UILabel()
        name.text = title
        name.font = .preferredFont(forTextStyle: .subheadline)
        name.textAlignment = .center
        name.adjustsFontSizeToFitWidth = true
        name.minimumScaleFactor = 0.75
        mark.preferredSymbolConfiguration = .init(pointSize: 20)
        for view in [screen, name, mark] { view.isUserInteractionEnabled = false }
        add(screen, name, mark)
        NSLayoutConstraint.activate([
            screen.topAnchor.constraint(equalTo: topAnchor),
            screen.centerXAnchor.constraint(equalTo: centerXAnchor),
            screen.widthAnchor.constraint(equalToConstant: Self.size.width),
            screen.heightAnchor.constraint(equalToConstant: Self.size.height),
            name.topAnchor.constraint(equalTo: screen.bottomAnchor, constant: 11),
            name.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 3),
            name.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -3),
            mark.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 11),
            mark.centerXAnchor.constraint(equalTo: centerXAnchor),
            mark.heightAnchor.constraint(equalToConstant: 24),
            mark.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        isAccessibilityElement = true
        accessibilityLabel = title
        registerForTraitChanges([AccentTrait.self, UITraitUserInterfaceStyle.self]) {
            (card: LookCard, _) in card.draw()
        }
        draw()
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isSelected: Bool { didSet { draw() } }
    override var isHighlighted: Bool { didSet { alpha = isHighlighted ? 0.6 : 1 } }

    private func draw() {
        mark.image = UIImage(systemName: isSelected ? "checkmark.circle.fill" : "circle")
        mark.tintColor = isSelected ? Look.accent : .tertiaryLabel
        // A layer takes a colour as it is now.
        let edge: UIColor = isSelected ? Look.accent : .separator
        screen.layer.borderColor = edge.resolvedColor(with: traitCollection).cgColor
        screen.layer.borderWidth = isSelected ? 2.5 : 1
        accessibilityTraits = isSelected ? [.button, .selected] : .button
    }
}

/// The home page in a few strokes: the mix, covers, artists, the mini player
/// and the tabs with the search apart.
private final class SmallScreen: UIView {
    init(_ style: UIUserInterfaceStyle, size: CGSize) {
        super.init(frame: CGRect(origin: .zero, size: size))
        overrideUserInterfaceStyle = style
        let dark = style == .dark
        backgroundColor = dark ? .black : .white
        let glass = dark ? UIColor(white: 1, alpha: 0.17) : UIColor(white: 0, alpha: 0.09)
        let quiet = dark ? UIColor(white: 1, alpha: 0.45) : UIColor(white: 0, alpha: 0.35)
        let side: CGFloat = 7
        let wide = size.width - 2 * side

        func part(_ frame: CGRect, _ radius: CGFloat, _ color: UIColor) {
            let part = UIView(frame: frame)
            part.backgroundColor = color
            part.layer.cornerRadius = radius
            part.layer.cornerCurve = .continuous
            addSubview(part)
        }

        // The title and the photo of the account.
        part(CGRect(x: side, y: 11, width: 31, height: 6), 3, .label)
        part(CGRect(x: size.width - side - 8, y: 10, width: 8, height: 8), 4, quiet)

        // VK Mix in colours of its own, with its two buttons.
        let mix = UIView(frame: CGRect(x: side, y: 24, width: wide, height: 35))
        let glow = CAGradientLayer()
        glow.frame = mix.bounds
        glow.startPoint = CGPoint(x: 0, y: 0)
        glow.endPoint = CGPoint(x: 1, y: 1)
        glow.colors = [
            Look.blue, UIColor(red: 0.45, green: 0.34, blue: 0.9, alpha: 1),
            UIColor(red: 0.2, green: 0.62, blue: 0.82, alpha: 1),
        ].map(\.cgColor)
        mix.layer.addSublayer(glow)
        mix.layer.cornerRadius = 8
        mix.layer.cornerCurve = .continuous
        mix.clipsToBounds = true
        addSubview(mix)
        part(CGRect(x: side + 5, y: 30, width: 20, height: 4), 2, .white)
        for x in [5.0, 29] {
            part(
                CGRect(x: side + x, y: 48, width: 21, height: 6), 3,
                .white.withAlphaComponent(0.35))
        }

        // Covers and artists, going on past the edge.
        let covers = [
            UIColor(red: 0.93, green: 0.56, blue: 0.35, alpha: 1),
            UIColor(red: 0.33, green: 0.66, blue: 0.6, alpha: 1),
            UIColor(red: 0.74, green: 0.42, blue: 0.62, alpha: 1),
        ]
        for (index, color) in covers.enumerated() {
            part(CGRect(x: side + CGFloat(index) * 28, y: 65, width: 25, height: 25), 5, color)
        }
        for (index, color) in (covers.reversed() + [covers[1]]).enumerated() {
            part(
                CGRect(x: side + CGFloat(index) * 19, y: 96, width: 16, height: 16), 8,
                color.withAlphaComponent(0.75))
        }

        // The mini player with how far the song has come, and the tabs.
        let player = CGRect(x: side, y: size.height - 32, width: wide, height: 11)
        part(player, 5.5, glass)
        part(CGRect(x: side + 4, y: player.minY + 2.5, width: 6, height: 6), 1.5, covers[0])
        part(CGRect(x: side + 13, y: player.minY + 4, width: 20, height: 3), 1.5, quiet)
        part(CGRect(x: side + 5, y: player.maxY - 1.5, width: 26, height: 1.5), 0.75, Look.accent)
        let bar = player.maxY + 3
        part(CGRect(x: side, y: bar, width: wide - 14, height: 11), 5.5, glass)
        part(CGRect(x: side + 9, y: bar + 2.5, width: 6, height: 6), 2, Look.accent)
        part(CGRect(x: side + 33, y: bar + 2.5, width: 6, height: 6), 2, quiet)
        part(CGRect(x: size.width - side - 11, y: bar, width: 11, height: 11), 5.5, glass)
    }

    required init?(coder: NSCoder) { fatalError() }
}

// MARK: Accents

private final class AccentsCell: UITableViewCell {
    var choose: ((Accent) -> Void)?

    private static let columns = 6
    private let dots = Accent.allCases.map(AccentDot.init)

    init() {
        super.init(style: .default, reuseIdentifier: nil)
        selectionStyle = .none
        let rows = UIStackView()
        rows.axis = .vertical
        rows.spacing = 4
        for start in stride(from: 0, to: dots.count, by: Self.columns) {
            let some = dots[start..<min(start + Self.columns, dots.count)]
            // The last row keeps the columns of the others.
            let empty = (some.count..<Self.columns).map { _ in UIView() }
            let row = UIStackView(arrangedSubviews: Array(some) as [UIView] + empty)
            row.distribution = .fillEqually
            rows.addArrangedSubview(row)
        }
        contentView.add(rows)
        NSLayoutConstraint.activate([
            rows.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 14),
            rows.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -14),
            rows.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 12),
            rows.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -12),
        ])
        for dot in dots {
            dot.addAction(
                UIAction { [weak self, weak dot] _ in
                    guard let self, let dot, !dot.isSelected else { return }
                    self.show(dot.accent)
                    self.choose?(dot.accent)
                }, for: .touchUpInside)
        }
        show(Preferences.shared.accent)
    }

    required init?(coder: NSCoder) { fatalError() }

    private func show(_ accent: Accent) {
        for dot in dots { dot.isSelected = dot.accent == accent }
    }
}

/// A colour to choose, in a ring once it is.
private final class AccentDot: UIControl {
    let accent: Accent

    private let ring = UIView()
    private let tick = UIImageView(image: UIImage(systemName: "checkmark"))

    init(_ accent: Accent) {
        self.accent = accent
        super.init(frame: .zero)
        let dot = UIView()
        dot.backgroundColor = accent.color
        dot.layer.cornerRadius = 14
        ring.layer.cornerRadius = 18
        ring.layer.borderWidth = 2
        tick.tintColor = .white
        tick.preferredSymbolConfiguration = .init(pointSize: 11, weight: .bold)
        for view in [ring, dot, tick] { view.isUserInteractionEnabled = false }
        add(ring, dot, tick)
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 44)
        ])
        for (view, side) in [(ring, 36.0), (dot, 28)] {
            view.widthAnchor.constraint(equalToConstant: side).isActive = true
            view.heightAnchor.constraint(equalToConstant: side).isActive = true
        }
        for view in [ring, dot, tick] {
            view.centerXAnchor.constraint(equalTo: centerXAnchor).isActive = true
            view.centerYAnchor.constraint(equalTo: centerYAnchor).isActive = true
        }
        isAccessibilityElement = true
        accessibilityLabel = accent.name
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (dot: AccentDot, _) in
            dot.draw()
        }
        draw()
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isSelected: Bool { didSet { draw() } }
    override var isHighlighted: Bool { didSet { alpha = isHighlighted ? 0.6 : 1 } }

    private func draw() {
        ring.isHidden = !isSelected
        tick.isHidden = !isSelected
        ring.layer.borderColor = accent.color.resolvedColor(with: traitCollection).cgColor
        accessibilityTraits = isSelected ? [.button, .selected] : .button
    }
}
