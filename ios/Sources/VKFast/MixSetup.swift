// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What the listener wants of VK Mix: one option of each of VK's groups.
final class MixSetupController: UIViewController, UICollectionViewDelegate {
    private var setup: MixSetup?
    private var chosen: [String: MixPick] = [:]
    private weak var behind: UIViewController?
    private lazy var list = UICollectionView(
        frame: .zero, collectionViewLayout: Self.layout())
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
        let header = UICollectionView.SupplementaryRegistration<SectionHeader>(
            elementKind: UICollectionView.elementKindSectionHeader
        ) { [weak self] header, _, place in
            let id = self?.items.sectionIdentifier(for: place.section)
            header.show(self?.setup?.groups.first { $0.id == id }?.title ?? "")
        }
        let source = UICollectionViewDiffableDataSource<String, MixPick>(collectionView: list) {
            list, place, pick in
            list.dequeueConfiguredReusableCell(using: chip, for: place, item: pick)
        }
        source.supplementaryViewProvider = { list, _, place in
            list.dequeueConfiguredReusableSupplementary(using: header, for: place)
        }
        return source
    }

    private static func layout() -> UICollectionViewLayout {
        UICollectionViewCompositionalLayout { _, _ in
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

/// An option on a piece of glass, blue once it is chosen.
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
        add(name)
        NSLayoutConstraint.activate([
            name.leadingAnchor.constraint(equalTo: leadingAnchor),
            name.trailingAnchor.constraint(equalTo: trailingAnchor),
            name.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ title: String) { name.text = title }
}
