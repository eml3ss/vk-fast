// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What the listener wants of VK Mix: one option of each of VK's groups.
final class MixSetupController: UIViewController, UICollectionViewDelegate {
    private var setup: MixSetup?
    private var chosen: [String: MixPick] = [:]
    private weak var behind: UIViewController?
    private lazy var list = UICollectionView(
        frame: .zero, collectionViewLayout: layout())
    private lazy var state = StateView { [weak self] in self?.load() }
    private lazy var items = source()

    /// `behind`: where a problem is shown once the sheet is gone.
    init(over behind: UIViewController?) {
        self.behind = behind
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Настроить VK Микс", "Set up VK Mix")
        let reset = UIBarButtonItem(
            title: say("Сбросить", "Reset"),
            primaryAction: UIAction { [weak self] _ in self?.finish(reset: true) })
        reset.isHidden = Store.shared.mixPicks.isEmpty
        navigationItem.leftBarButtonItem = reset
        let done = UIBarButtonItem(
            systemItem: .done, primaryAction: UIAction { [weak self] _ in self?.finish() })
        done.isEnabled = false
        navigationItem.rightBarButtonItem = done
        list.backgroundColor = .clear
        list.delegate = self
        view.add(list, state)
        list.fill(view)
        NSLayoutConstraint.activate([
            state.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            state.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            state.widthAnchor.constraint(equalTo: view.widthAnchor, constant: -64),
        ])
        load()
    }

    private func load() {
        state.isHidden = false
        state.show(nil)
        Task { [weak self] in
            do {
                let setup = try await Store.shared.core.mixSetup()
                self?.show(setup)
            } catch {
                if case Failure.SignedOut = error {
                    Store.shared.report(error, over: self)
                }
                self?.state.show(error.text)
            }
        }
    }

    private func show(_ setup: MixSetup) {
        self.setup = setup
        state.isHidden = true
        navigationItem.rightBarButtonItem?.isEnabled = true
        for group in setup.groups {
            chosen[group.id] = group.options.first { $0.option == group.chosen }
        }
        var shown = NSDiffableDataSourceSnapshot<String, MixPick>()
        for group in setup.groups where !group.options.isEmpty {
            shown.appendSections([group.id])
            shown.appendItems(group.options)
        }
        items.apply(shown, animatingDifferences: false)
    }

    private func finish(reset: Bool = false) {
        let picks = reset ? [] : setup?.groups.compactMap { chosen[$0.id] } ?? []
        let mix = setup?.mixId ?? ""
        let behind = behind
        dismiss(animated: true)
        Store.shared.tuneMix(mixId: mix, picks, over: behind)
    }

    private func source() -> UICollectionViewDiffableDataSource<String, MixPick> {
        let chip = UICollectionView.CellRegistration<ChipCell, MixPick> {
            [weak self] cell, _, pick in
            cell.show(pick.title, chosen: self?.chosen[pick.category] == pick)
        }
        let mood = UICollectionView.CellRegistration<MoodCell, MixPick> {
            [weak self] cell, _, pick in
            cell.show(pick, chosen: self?.chosen[pick.category] == pick)
        }
        let header = UICollectionView.SupplementaryRegistration<SectionHeader>(
            elementKind: UICollectionView.elementKindSectionHeader
        ) { [weak self] header, _, place in
            let id = self?.items.sectionIdentifier(for: place.section)
            header.show(self?.setup?.groups.first { $0.id == id }?.title ?? "")
        }
        let source = UICollectionViewDiffableDataSource<String, MixPick>(collectionView: list) {
            [weak self] list, place, pick in
            self?.pictured(pick.category) == true
                ? list.dequeueConfiguredReusableCell(using: mood, for: place, item: pick)
                : list.dequeueConfiguredReusableCell(using: chip, for: place, item: pick)
        }
        source.supplementaryViewProvider = { list, _, place in
            list.dequeueConfiguredReusableSupplementary(using: header, for: place)
        }
        return source
    }

    private func pictured(_ id: String) -> Bool {
        setup?.groups.first { $0.id == id }?.pictured ?? false
    }

    private func layout() -> UICollectionViewLayout {
        UICollectionViewCompositionalLayout { [weak self] index, _ in
            if let id = self?.items.sectionIdentifier(for: index), self?.pictured(id) == true {
                return HomeController.row(
                    width: MoodCell.side, height: MoodCell.side + 24, stops: false)
            }
            let item = NSCollectionLayoutItem(
                layoutSize: .init(widthDimension: .estimated(90), heightDimension: .absolute(40)))
            let group = NSCollectionLayoutGroup.horizontal(
                layoutSize: .init(
                    widthDimension: .fractionalWidth(1), heightDimension: .absolute(40)),
                subitems: [item])
            group.interItemSpacing = .fixed(8)
            let section = NSCollectionLayoutSection(group: group)
            section.interGroupSpacing = 8
            section.contentInsets = .init(
                top: 0, leading: Look.margin, bottom: 0, trailing: Look.margin)
            section.boundarySupplementaryItems = [SectionHeader.item()]
            return section
        }
    }

    func collectionView(_ list: UICollectionView, didSelectItemAt place: IndexPath) {
        list.deselectItem(at: place, animated: false)
        guard let pick = items.itemIdentifier(for: place) else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        // A second tap takes the choice back.
        chosen[pick.category] = chosen[pick.category] == pick ? nil : pick
        var shown = items.snapshot()
        shown.reconfigureItems(shown.itemIdentifiers(inSection: pick.category))
        items.apply(shown, animatingDifferences: false)
    }
}

/// A mood: VK's icon on a piece of glass, outlined once it is chosen.
private final class MoodCell: UICollectionViewCell {
    static let side: CGFloat = 82

    private let glass = Glass()
    private let icon = Picture(icon: 52)
    private let name = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        glass.cornerConfiguration = .corners(radius: 20)
        glass.layer.cornerRadius = 20
        glass.layer.cornerCurve = .continuous
        name.font = .rounded(12.75, .medium, style: .footnote)
        name.textAlignment = .center
        name.adjustsFontSizeToFitWidth = true
        name.minimumScaleFactor = 0.8
        contentView.add(glass, name)
        glass.contentView.add(icon)
        NSLayoutConstraint.activate([
            glass.topAnchor.constraint(equalTo: contentView.topAnchor),
            glass.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            glass.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            glass.heightAnchor.constraint(equalTo: glass.widthAnchor),
            icon.centerXAnchor.constraint(equalTo: glass.contentView.centerXAnchor),
            icon.centerYAnchor.constraint(equalTo: glass.contentView.centerYAnchor),
            icon.widthAnchor.constraint(equalToConstant: 52),
            icon.heightAnchor.constraint(equalToConstant: 52),
            name.topAnchor.constraint(equalTo: glass.bottomAnchor, constant: 6),
            name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            name.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ pick: MixPick, chosen: Bool) {
        icon.show(pick.iconUrl)
        name.text = pick.title
        name.textColor = chosen ? Look.accent : .label
        glass.layer.borderColor = Look.accent.resolvedColor(with: traitCollection).cgColor
        glass.layer.borderWidth = chosen ? 2 : 0
        isAccessibilityElement = true
        accessibilityLabel = pick.title
        accessibilityTraits = chosen ? [.button, .selected] : .button
    }
}

/// An option on a piece of glass, in the accent once it is chosen.
private final class ChipCell: UICollectionViewCell {
    private let glass = Glass()
    private let name = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(15, .medium, style: .subheadline)
        contentView.add(glass)
        glass.fill(contentView)
        glass.contentView.add(name)
        NSLayoutConstraint.activate([
            name.leadingAnchor.constraint(equalTo: glass.contentView.leadingAnchor, constant: 16),
            name.trailingAnchor.constraint(
                equalTo: glass.contentView.trailingAnchor, constant: -16),
            name.centerYAnchor.constraint(equalTo: glass.contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet {
            UIView.animate(withDuration: 0.18, delay: 0, options: [.allowUserInteraction]) {
                self.contentView.transform =
                    self.isHighlighted ? .init(scaleX: 0.96, y: 0.96) : .identity
            }
        }
    }

    func show(_ title: String, chosen: Bool) {
        name.text = title
        name.textColor = chosen ? .white : .label
        let effect = UIGlassEffect(style: .regular)
        effect.tintColor = chosen ? Look.accent : nil
        glass.effect = effect
        accessibilityTraits = chosen ? [.button, .selected] : .button
    }
}

/// The name of a section, level with its cards.
final class SectionHeader: UICollectionReusableView {
    private let name = UILabel()
    private let way = UIImageView(image: UIImage(systemName: "chevron.right"))
    private var open: (() -> Void)?
    private let button = UIButton(configuration: .plain())
    private var act: (() -> Void)?
    /// What the heading is over, as the screen counts it.
    var section: AnyHashable?

    static func item() -> NSCollectionLayoutBoundarySupplementaryItem {
        .init(
            layoutSize: .init(
                widthDimension: .fractionalWidth(1), heightDimension: .absolute(70)),
            elementKind: UICollectionView.elementKindSectionHeader, alignment: .top)
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(22, .bold, style: .title3)
        name.adjustsFontForContentSizeCategory = true
        accessibilityTraits = .header
        way.preferredSymbolConfiguration = .init(pointSize: 15, weight: .semibold)
        way.tintColor = .tertiaryLabel
        way.isHidden = true
        button.configuration?.contentInsets = .init(top: 6, leading: 10, bottom: 6, trailing: 0)
        button.isHidden = true
        button.addAction(
            UIAction { [weak self] _ in self?.act?() }, for: .primaryActionTriggered)
        add(name, way, button)
        addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tap)))
        NSLayoutConstraint.activate([
            name.leadingAnchor.constraint(equalTo: leadingAnchor),
            name.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -20),
            button.trailingAnchor.constraint(equalTo: trailingAnchor),
            button.centerYAnchor.constraint(equalTo: name.centerYAnchor),
            way.leadingAnchor.constraint(equalTo: name.trailingAnchor, constant: 7),
            way.centerYAnchor.constraint(equalTo: name.centerYAnchor, constant: 1),
            name.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// With `open` the heading leads to all there is; `action` is a button at
    /// its other end.
    func show(
        _ title: String, open: (() -> Void)? = nil, action: (title: String, act: () -> Void)? = nil
    ) {
        act = action?.act
        button.isHidden = action == nil
        button.configuration?.title = action?.title
        name.text = title
        self.open = open
        way.isHidden = open == nil
        accessibilityTraits = open == nil ? .header : [.header, .button]
    }

    @objc private func tap() { open?() }
}
