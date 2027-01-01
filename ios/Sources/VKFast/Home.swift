// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// VK's Home: the mix, the playlists made for the listener, mixes by artist,
/// genre and mood, friends' playlists and the editors' picks.
final class HomeController: UIViewController, UICollectionViewDelegate {
    private enum Section: Hashable {
        case mix, shortcuts, collections, artists, genres, moods, friends, editorial
    }

    private enum Item: Hashable {
        case mix
        case card(Section, Card)
        case artist(ArtistTile)
        case tile(Tile)
        case friend(FriendCard)
    }

    private var home: Home?
    private var loading = false
    private var asked = false
    private var loaded = Date.distantPast
    /// The listener's own music, known by its name until VK counts it.
    private var library = Card(
        id: "library", title: say("Библиотека", "Library"), subtitle: "", coverUrl: nil)
    private lazy var list = UICollectionView(frame: .zero, collectionViewLayout: layout())
    private lazy var items = source()
    private var flying: FlyingTitle?
    private var veil: TopVeil?

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Главная", "Home")
        // Said by the title on the page.
        navigationItem.titleView = UIView()
        navigationItem.rightBarButtonItem = accountButton()
        view.backgroundColor = .systemBackground
        list.backgroundColor = .clear
        list.delegate = self
        list.alwaysBounceVertical = true
        let refresh = UIRefreshControl()
        refresh.addAction(UIAction { [weak self] _ in self?.load(asked: true) }, for: .valueChanged)
        list.refreshControl = refresh
        view.add(list)
        list.fill(view)
        setContentScrollView(list)
        veil = TopVeil(over: list)
        clearBar()
        flying = FlyingTitle(
            say("Главная", "Home"), over: list,
            beside: navigationItem.rightBarButtonItem?.customView)
        NotificationCenter.default.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        NotificationCenter.default.addObserver(
            self, selector: #selector(comeBack),
            name: UIApplication.willEnterForegroundNotification, object: nil)
        // The page of the last run stands until VK gives a new one.
        home = Store.shared.core.knownHome()
        if let card = Store.shared.core.knownLibraryCard() { library = card }
        fill()
        load()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        flying?.lay()
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        flying?.lay()
    }

    // MARK: Loading

    /// After a long while away VK has new playlists.
    @objc private func comeBack() {
        if Date().timeIntervalSince(loaded) > 3600 { load() }
    }

    /// `asked`: pulled down by the listener, who is told when it fails.
    private func load(asked: Bool = false) {
        guard !loading else {
            if asked { self.asked = true }
            return
        }
        self.asked = asked
        loading = true
        Task { [weak self] in
            // Home does without the count if VK does not give it.
            guard let card = try? await Store.shared.core.libraryCard(), let self,
                card != self.library
            else { return }
            self.library = card
            self.fill()
        }
        Task { [weak self] in
            let result: Result<Home, Error>
            do { result = .success(try await Store.shared.core.home()) } catch {
                result = .failure(error)
            }
            guard let self else { return }
            self.loading = false
            self.list.refreshControl?.endRefreshing()
            switch result {
            case .success(let home):
                self.loaded = Date()
                guard home != self.home else { return }
                self.home = home
                self.fill()
            case .failure(let error):
                if case Failure.SignedOut = error {
                    Store.shared.report(error, over: self)
                } else if self.home == nil {
                    self.fill(problem: error.text)
                } else if self.asked {
                    Store.shared.report(error, over: self)
                }
            }
        }
    }

    private var problem: String?

    private func fill(problem new: String? = nil) {
        problem = new ?? (home == nil && !loading ? problem : nil)
        var shown = NSDiffableDataSourceSnapshot<Section, Item>()
        shown.appendSections([.mix])
        shown.appendItems([.mix])
        shown.appendSections([.shortcuts])
        shown.appendItems(
            ([library] + (home?.recent.map { [$0] } ?? [])).map { .card(.shortcuts, $0) })
        func add(_ section: Section, _ items: [Item]) {
            guard !items.isEmpty else { return }
            shown.appendSections([section])
            // VK may send one card twice; here every item is one.
            var seen = Set<Item>()
            shown.appendItems(items.filter { seen.insert($0).inserted })
        }
        if let home {
            add(.collections, home.collections.map { .card(.collections, $0) })
            add(.artists, home.artistMixes.map { .artist($0) })
            add(.genres, home.genres.map { .tile($0) })
            add(.moods, home.moods.map { .tile($0) })
            add(.friends, home.friends.map { .friend($0) })
            add(.editorial, home.editorial.map { .card(.editorial, $0) })
        }
        items.apply(shown, animatingDifferences: false)
        // The group of shortcuts is as wide as there are of them.
        list.collectionViewLayout.invalidateLayout()
        showState(problem)
        showPlayback()
    }

    private lazy var state = StateView { [weak self] in
        self?.load()
        self?.fill()
    }

    /// A wheel or the reason below the mix while there is nothing else.
    private func showState(_ problem: String?) {
        if home != nil {
            state.removeFromSuperview()
            return
        }
        if state.superview == nil {
            view.add(state)
            NSLayoutConstraint.activate([
                state.centerXAnchor.constraint(equalTo: view.centerXAnchor),
                state.centerYAnchor.constraint(equalTo: view.centerYAnchor, constant: 120),
                state.widthAnchor.constraint(equalTo: view.widthAnchor, constant: -64),
            ])
        }
        state.show(problem)
    }

    // MARK: Cells

    private func source() -> UICollectionViewDiffableDataSource<Section, Item> {
        let mix = UICollectionView.CellRegistration<MixCell, Void> { [weak self] cell, _, _ in
            cell.play = { Store.shared.play(.own, over: self) }
            cell.setUp = { self?.openMixSetup() }
        }
        let shortcut = UICollectionView.CellRegistration<ShortcutCell, Card> { cell, _, card in
            cell.show(card)
        }
        let collection = UICollectionView.CellRegistration<CollectionCell, Card> {
            [weak self] cell, _, card in
            cell.show(card) { Store.shared.play(.page(card.id), over: self) }
        }
        let card = UICollectionView.CellRegistration<CoverCell, Card> { [weak self] cell, _, card in
            cell.show(card) { Store.shared.play(.page(card.id), over: self) }
        }
        let friend = UICollectionView.CellRegistration<FriendCell, FriendCard> {
            [weak self] cell, _, friend in
            cell.show(friend) { song in
                if let song {
                    Store.shared.play(song, of: friend.card.id, over: self)
                } else {
                    Store.shared.play(.page(friend.card.id), over: self)
                }
            }
        }
        let artist = UICollectionView.CellRegistration<ArtistCell, ArtistTile> {
            [weak self] cell, _, tile in
            cell.show(tile) { Store.shared.play(.mix(tile.id), over: self) }
        }
        let tile = UICollectionView.CellRegistration<TileCell, Tile> { [weak self] cell, _, tile in
            cell.show(tile) { Store.shared.play(.mix(tile.id), over: self) }
        }
        let source = UICollectionViewDiffableDataSource<Section, Item>(collectionView: list) {
            list, place, item in
            switch item {
            case .mix:
                list.dequeueConfiguredReusableCell(using: mix, for: place, item: ())
            case .card(.shortcuts, let item):
                list.dequeueConfiguredReusableCell(using: shortcut, for: place, item: item)
            case .card(.collections, let item):
                list.dequeueConfiguredReusableCell(using: collection, for: place, item: item)
            case .card(_, let item):
                list.dequeueConfiguredReusableCell(using: card, for: place, item: item)
            case .friend(let item):
                list.dequeueConfiguredReusableCell(using: friend, for: place, item: item)
            case .artist(let item):
                list.dequeueConfiguredReusableCell(using: artist, for: place, item: item)
            case .tile(let item):
                list.dequeueConfiguredReusableCell(using: tile, for: place, item: item)
            }
        }
        let header = UICollectionView.SupplementaryRegistration<SectionHeader>(
            elementKind: UICollectionView.elementKindSectionHeader
        ) { [weak self] header, _, place in
            guard let self, let section = self.items.sectionIdentifier(for: place.section) else {
                return
            }
            header.show(self.name(of: section))
        }
        source.supplementaryViewProvider = { list, _, place in
            list.dequeueConfiguredReusableSupplementary(using: header, for: place)
        }
        return source
    }

    private func name(of section: Section) -> String {
        switch section {
        case .mix, .shortcuts: ""
        case .collections: say("Подборки для вас", "Made for you")
        case .artists: say("Микс по исполнителям", "Artist mixes")
        case .genres: say("Жанры", "Genres")
        case .moods: say("Настроения и занятия", "Moods and activities")
        case .friends: say("Слушайте друг друга", "Listen with friends")
        case .editorial:
            home?.editorialTitle.isEmpty == false
                ? home!.editorialTitle : say("Собрано редакцией", "From the editors")
        }
    }

    private func layout() -> UICollectionViewLayout {
        UICollectionViewCompositionalLayout { [weak self] index, _ in
            guard let self, let section = self.items.sectionIdentifier(for: index) else {
                return nil
            }
            switch section {
            case .mix:
                return Self.fixed(count: 1, height: 184, top: 4)
            case .shortcuts:
                let count = self.items.snapshot().numberOfItems(inSection: .shortcuts)
                return Self.fixed(count: count, height: 64, top: 10)
            case .collections:
                return Self.row(
                    width: CollectionCell.size.width, height: CollectionCell.size.height)
            case .editorial:
                return Self.row(width: CoverCell.side, height: CoverCell.side + 62)
            case .artists:
                return Self.row(width: ArtistCell.side, height: ArtistCell.side + 46)
            case .friends:
                return Self.row(width: FriendCell.size.width, height: FriendCell.size.height)
            case .genres, .moods:
                return Self.row(width: 200, height: 54, rows: 2)
            }
        }
    }

    /// A few cards that share the width.
    private static func fixed(count: Int, height: CGFloat, top: CGFloat)
        -> NSCollectionLayoutSection
    {
        let item = NSCollectionLayoutItem(
            layoutSize: .init(
                widthDimension: .fractionalWidth(1 / CGFloat(max(count, 1))),
                heightDimension: .fractionalHeight(1)))
        let group = NSCollectionLayoutGroup.horizontal(
            layoutSize: .init(
                widthDimension: .fractionalWidth(1), heightDimension: .absolute(height)),
            repeatingSubitem: item, count: max(count, 1))
        group.interItemSpacing = .fixed(10)
        let section = NSCollectionLayoutSection(group: group)
        section.contentInsets = .init(
            top: top, leading: Look.margin, bottom: 0, trailing: Look.margin)
        return section
    }

    /// A named row that scrolls aside and stops at its cards.
    static func row(
        width: CGFloat, height: CGFloat, rows: Int = 1, stops: Bool = true, gap: CGFloat = 12,
        between: CGFloat? = nil
    ) -> NSCollectionLayoutSection {
        let item = NSCollectionLayoutItem(
            layoutSize: .init(
                widthDimension: .fractionalWidth(1), heightDimension: .absolute(height)))
        let whole = height * CGFloat(rows) + gap * CGFloat(rows - 1)
        let group = NSCollectionLayoutGroup.vertical(
            layoutSize: .init(
                widthDimension: .absolute(width), heightDimension: .absolute(whole)),
            subitems: Array(repeating: item, count: rows))
        group.interItemSpacing = .fixed(gap)
        let section = NSCollectionLayoutSection(group: group)
        section.interGroupSpacing = between ?? gap
        section.contentInsets = .init(
            top: 0, leading: Look.margin, bottom: 0, trailing: Look.margin)
        section.orthogonalScrollingBehavior =
            stops ? .continuousGroupLeadingBoundary : .continuous
        section.boundarySupplementaryItems = [SectionHeader.item()]
        return section
    }

    // MARK: Playing

    @objc private func showPlayback() {
        for cell in list.visibleCells { (cell as? PlaybackCell)?.showPlayback() }
    }

    func collectionView(
        _ list: UICollectionView, willDisplay cell: UICollectionViewCell, forItemAt: IndexPath
    ) {
        (cell as? PlaybackCell)?.showPlayback()
    }

    func collectionView(_ list: UICollectionView, didSelectItemAt place: IndexPath) {
        list.deselectItem(at: place, animated: true)
        switch items.itemIdentifier(for: place) {
        case .mix: Store.shared.play(.own, over: self)
        case .card(_, let card) where card.id == LibraryController.id:
            // It has a tab of its own.
            (tabBarController as? MainTabs)?.showLibrary()
        case .card(_, let card): open(card, from: place)
        case .friend(let friend): open(friend.card, from: place)
        case .artist(let tile): Store.shared.play(.mix(tile.id), over: self)
        case .tile(let tile): Store.shared.play(.mix(tile.id), over: self)
        case nil: break
        }
    }

    private func openMixSetup() {
        let sheet = UINavigationController(rootViewController: MixSetupController(over: self))
        sheet.view.backgroundColor = Self.sheetGround
        sheet.sheetPresentationController?.detents = [.medium(), .large()]
        sheet.sheetPresentationController?.prefersGrabberVisible = true
        present(sheet, animated: true)
    }

    private func open(_ card: Card, from place: IndexPath) {
        let page = PageController(card: card)
        // The cover grows into the page, and goes back into its place.
        page.grow { [weak self] in
            switch self?.list.cellForItem(at: place) {
            case let cell as CoverCell: cell.cover
            case let cell as CollectionCell: cell.contentView
            case let cell as FriendCell: cell.contentView
            case let cell as ShortcutCell: cell.cover
            default: nil
            }
        }
        navigationController?.pushViewController(page, animated: true)
    }
}

/// A wheel, or what went wrong with a button to try again.
final class StateView: UIStackView {
    private let wheel = UIActivityIndicatorView(style: .medium)
    private let text = UILabel()
    private let again = UIButton(configuration: .pane())

    init(retry: @escaping () -> Void) {
        super.init(frame: .zero)
        axis = .vertical
        alignment = .center
        spacing = 14
        text.numberOfLines = 0
        text.textAlignment = .center
        text.textColor = .secondaryLabel
        text.font = .preferredFont(forTextStyle: .subheadline)
        again.configuration?.title = say("Повторить", "Try again")
        again.addAction(UIAction { _ in retry() }, for: .primaryActionTriggered)
        [wheel, text, again].forEach(addArrangedSubview)
    }

    required init(coder: NSCoder) { fatalError() }

    func show(_ problem: String?) {
        problem == nil ? wheel.startAnimating() : wheel.stopAnimating()
        text.text = problem
        text.isHidden = problem == nil
        again.isHidden = problem == nil
    }

    /// Nothing went wrong, there is just nothing to show.
    func tell(_ words: String) {
        show(words)
        again.isHidden = true
    }
}

/// A cell with a sign of what plays.
@MainActor
protocol PlaybackCell {
    func showPlayback()
}

/// The listener's own mix, over colours that move while it plays.
private final class MixCell: UICollectionViewCell, PlaybackCell {
    private let glow = GlowView()
    private let listen = UIButton(configuration: .clearPane())
    private let choose = UIButton(configuration: .clearPane())
    var play: (() -> Void)?
    var setUp: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.backgroundColor = UIColor(red: 0.1, green: 0.16, blue: 0.42, alpha: 1)
        contentView.clipsToBounds = true
        contentView.layer.cornerRadius = 28
        contentView.layer.cornerCurve = .continuous
        contentView.overrideUserInterfaceStyle = .dark
        let name = UILabel()
        name.text = say("VK Микс", "VK Mix")
        name.font = .rounded(28, .bold, style: .title1)
        name.textColor = .white
        let about = UILabel()
        about.text = say("Музыкальные рекомендации для вас", "Music recommendations for you")
        about.font = .rounded(14.5, .regular, style: .subheadline)
        about.textColor = .white.withAlphaComponent(0.8)
        for button in [listen, choose] {
            button.configuration?.cornerStyle = .capsule
            button.configuration?.baseForegroundColor = .white
            button.configuration?.imagePadding = 7
            button.configuration?.contentInsets = .init(top: 0, leading: 12, bottom: 0, trailing: 12)
            button.configuration?.titleLineBreakMode = .byTruncatingTail
            button.configuration?.preferredSymbolConfigurationForImage = .init(
                pointSize: 14, weight: .semibold)
            button.configuration?.titleTextAttributesTransformer = .init { old in
                var new = old
                new.font = UIFont.rounded(15.5, .semibold, style: .subheadline)
                return new
            }
        }
        listen.addAction(UIAction { [weak self] _ in self?.play?() }, for: .primaryActionTriggered)
        choose.addAction(UIAction { [weak self] _ in self?.setUp?() }, for: .primaryActionTriggered)
        let buttons = UIStackView(arrangedSubviews: [listen, choose])
        buttons.distribution = .fillEqually
        buttons.spacing = 10
        contentView.add(glow, name, about, buttons)
        glow.fill(contentView)
        NSLayoutConstraint.activate([
            name.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 20),
            name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            name.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),
            about.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 2),
            about.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            about.trailingAnchor.constraint(equalTo: name.trailingAnchor),
            buttons.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
            buttons.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16),
            buttons.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -16),
            buttons.heightAnchor.constraint(equalToConstant: 46),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func showPlayback() {
        let sign = PlayButton.sign(of: Source.own.id)
        listen.configuration?.showsActivityIndicator = sign == .loading
        listen.configuration?.image =
            sign == .loading
            ? nil : UIImage(systemName: sign == .pause ? "pause.fill" : "play.fill")
        listen.configuration?.title =
            sign == .pause ? say("Пауза", "Pause") : say("Слушать", "Listen")
        // What was chosen stands in place of the offer to choose.
        choose.configuration?.title =
            Store.shared.mixPicks.first?.title ?? say("Настроить", "Set up")
        choose.configuration?.image = UIImage(systemName: "slider.horizontal.3")
        glow.moves = sign == .pause
    }
}

/// The listener's own music, or what was played lately.
private final class ShortcutCell: UICollectionViewCell, PlaybackCell {
    let cover = Picture(side: 48, radius: 10)
    private let veil = PlayingVeil(tall: 20)
    private let name = UILabel()
    private let about = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        // Glass that plays with the touch itself may keep it from the card.
        let glass = Glass()
        glass.round(18)
        name.font = .rounded(14.5, .semibold, style: .subheadline)
        about.font = .rounded(12.5, .regular, style: .footnote)
        about.textColor = .secondaryLabel
        let text = UIStackView(arrangedSubviews: [name, about])
        text.axis = .vertical
        text.spacing = 1
        contentView.add(glass)
        glass.fill(contentView)
        glass.contentView.add(cover, text)
        cover.add(veil)
        veil.fill(cover)
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 8),
            cover.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            cover.widthAnchor.constraint(equalToConstant: 48),
            cover.heightAnchor.constraint(equalToConstant: 48),
            text.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 10),
            text.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -10),
            text.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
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

    private var id = ""

    func show(_ card: Card) {
        id = card.id
        cover.show(card.coverUrl)
        name.text = card.title
        about.text = card.subtitle
        about.isHidden = card.subtitle.isEmpty
        showPlayback()
    }

    func showPlayback() {
        let current = Store.shared.now.from == id
        name.textColor = current ? Look.accent : .label
        veil.show(current, of: id)
    }
}

/// A playlist: its cover with a glass button, and its name.
final class CoverCell: UICollectionViewCell, PlaybackCell {
    static let side: CGFloat = 172

    let cover = Picture(side: side, radius: 16)
    private let name = UILabel()
    private let about = UILabel()
    private let button = PlayButton(points: 15)
    private var id = ""
    private var play: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(14.5, .semibold, style: .subheadline)
        name.numberOfLines = 1
        about.font = .rounded(12.5, .regular, style: .footnote)
        about.textColor = .secondaryLabel
        about.numberOfLines = 2
        contentView.add(cover, name, about, button)
        _ = FootShade(on: cover)
        button.addAction(UIAction { [weak self] _ in self?.play?() }, for: .primaryActionTriggered)
        NSLayoutConstraint.activate([
            cover.topAnchor.constraint(equalTo: contentView.topAnchor),
            cover.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            cover.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            cover.heightAnchor.constraint(equalTo: cover.widthAnchor),
            button.trailingAnchor.constraint(equalTo: cover.trailingAnchor, constant: -8),
            button.bottomAnchor.constraint(equalTo: cover.bottomAnchor, constant: -8),
            button.widthAnchor.constraint(equalToConstant: 44),
            button.heightAnchor.constraint(equalToConstant: 44),
            name.topAnchor.constraint(equalTo: cover.bottomAnchor, constant: 8),
            name.leadingAnchor.constraint(equalTo: cover.leadingAnchor, constant: 0),
            name.trailingAnchor.constraint(equalTo: cover.trailingAnchor),
            about.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 1),
            about.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            about.trailingAnchor.constraint(equalTo: name.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ card: Card, play: @escaping () -> Void) {
        id = card.id
        self.play = play
        cover.show(card.coverUrl)
        name.text = card.title
        about.text = card.subtitle
        showPlayback()
    }

    func showPlayback() { button.follow(id) }
}

/// A playlist VK made for the listener: its picture over the whole card, the
/// names at the top on a shade of the picture's own colour, as on the desktop.
private final class CollectionCell: UICollectionViewCell, PlaybackCell {
    static let size = CGSize(width: 188, height: 228)

    private let picture = Picture(side: 228, radius: 20)
    private let shade = TopShade()
    private let name = UILabel()
    private let about = UILabel()
    private let button = PlayButton(points: 16)
    private var id = ""
    private var play: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.clipsToBounds = true
        contentView.layer.cornerRadius = 20
        contentView.layer.cornerCurve = .continuous
        picture.changed = { [weak self] in self?.shade.show($0?.average) }
        name.font = .rounded(23, .bold, style: .title2)
        name.numberOfLines = 2
        name.textColor = .white
        about.font = .rounded(13.5, .medium, style: .footnote)
        about.numberOfLines = 3
        about.textColor = .white.withAlphaComponent(0.9)
        button.addAction(UIAction { [weak self] _ in self?.play?() }, for: .primaryActionTriggered)
        contentView.add(picture, shade, name, about, button)
        _ = FootShade(on: picture)
        picture.fill(contentView)
        shade.fill(contentView)
        NSLayoutConstraint.activate([
            name.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 14),
            name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
            name.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -14),
            about.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 5),
            about.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            about.trailingAnchor.constraint(equalTo: name.trailingAnchor),
            button.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -11),
            button.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -11),
            button.widthAnchor.constraint(equalToConstant: 44),
            button.heightAnchor.constraint(equalToConstant: 44),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ card: Card, play: @escaping () -> Void) {
        id = card.id
        self.play = play
        picture.show(card.coverUrl)
        name.text = card.title
        about.text = card.subtitle
        showPlayback()
    }

    func showPlayback() { button.follow(id) }
}

/// Dark at the top, in the picture's own colour, and gone over the lower
/// third, which stays as vivid as it is.
private final class TopShade: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    /// Enough steps for an even S-curve.
    private static let steps = (0...12).map { CGFloat($0) / 12 }

    func show(_ color: UIColor?) {
        var (red, green, blue): (CGFloat, CGFloat, CGFloat) = (0.09, 0.14, 0.22)
        if let color {
            color.getRed(&red, green: &green, blue: &blue, alpha: nil)
            // A little of it over a nearly black ground.
            (red, green, blue) = (0.05 + red * 0.23, 0.05 + green * 0.23, 0.06 + blue * 0.23)
        }
        guard let layer = layer as? CAGradientLayer else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer.locations = Self.steps.map { NSNumber(value: $0) }
        layer.colors = Self.steps.map { place in
            let left = ((0.7 - place) / 0.7).clamped(0...1)
            let strength = 0.72 * left * left * (3 - 2 * left)
            return UIColor(red: red, green: green, blue: blue, alpha: strength).cgColor
        }
        CATransaction.commit()
    }
}

/// A mix by an artist: a round photo with a glass button.
private final class ArtistCell: UICollectionViewCell, PlaybackCell {
    static let side: CGFloat = 136

    private let photo = Picture(side: side, radius: side / 2)
    private let button = PlayButton(points: 15)
    private let name = UILabel()
    private let about = UILabel()
    private var id = ""
    private var play: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(14.5, .semibold, style: .subheadline)
        about.font = .rounded(12.5, .regular, style: .footnote)
        about.textColor = .secondaryLabel
        for label in [name, about] { label.textAlignment = .center }
        contentView.add(photo, button, name, about)
        _ = FootShade(on: photo)
        button.addAction(UIAction { [weak self] _ in self?.play?() }, for: .primaryActionTriggered)
        NSLayoutConstraint.activate([
            photo.topAnchor.constraint(equalTo: contentView.topAnchor),
            photo.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            photo.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            photo.heightAnchor.constraint(equalTo: photo.widthAnchor),
            button.trailingAnchor.constraint(equalTo: photo.trailingAnchor),
            button.bottomAnchor.constraint(equalTo: photo.bottomAnchor),
            button.widthAnchor.constraint(equalToConstant: 42),
            button.heightAnchor.constraint(equalToConstant: 42),
            name.topAnchor.constraint(equalTo: photo.bottomAnchor, constant: 8),
            name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            name.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            about.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 1),
            about.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            about.trailingAnchor.constraint(equalTo: name.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ tile: ArtistTile, play: @escaping () -> Void) {
        id = tile.id
        self.play = play
        name.text = tile.title
        about.text = tile.subtitle
        photo.show(tile.photoUrl)
        showPlayback()
    }

    func showPlayback() { button.follow(id) }
}

/// A friend's playlist: VK's picture with the names, and its first songs.
private final class FriendCell: UICollectionViewCell, PlaybackCell {
    private static let head: CGFloat = 122
    static let size = CGSize(width: 296, height: head + 8 + 3 * SongRow.height + 8)

    private let picture = Picture(side: 296, radius: 24)
    private let matches = UILabel()
    private let name = UILabel()
    private let friend = UILabel()
    private let photo = Picture(side: 22, radius: 11)
    private let button = PlayButton(points: 17)
    private let rows = (0..<3).map { _ in SongRow() }
    private var id = ""
    private var play: ((Song?) -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.backgroundColor = .secondarySystemBackground
        contentView.clipsToBounds = true
        contentView.layer.cornerRadius = 24
        contentView.layer.cornerCurve = .continuous
        let veil = UIView()
        veil.backgroundColor = .black.withAlphaComponent(0.22)
        name.font = .rounded(21, .bold, style: .title3)
        friend.font = .rounded(13.5, .medium, style: .footnote)
        for label in [matches, name, friend] { label.textColor = .white }
        let owner = UIStackView(arrangedSubviews: [photo, friend])
        owner.spacing = 7
        owner.alignment = .center
        button.addAction(
            UIAction { [weak self] _ in self?.play?(nil) }, for: .primaryActionTriggered)
        let songs = UIStackView(arrangedSubviews: rows)
        songs.axis = .vertical
        for row in rows {
            row.tapped = { [weak self] song in self?.play?(song) }
        }
        contentView.add(picture, matches, name, owner, button, songs)
        picture.add(veil)
        veil.fill(picture)
        _ = FootShade(on: picture)
        NSLayoutConstraint.activate([
            picture.topAnchor.constraint(equalTo: contentView.topAnchor),
            picture.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            picture.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            picture.heightAnchor.constraint(equalToConstant: Self.head),
            matches.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 14),
            matches.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
            matches.trailingAnchor.constraint(
                equalTo: contentView.trailingAnchor, constant: -16),
            owner.leadingAnchor.constraint(equalTo: matches.leadingAnchor),
            owner.bottomAnchor.constraint(equalTo: picture.bottomAnchor, constant: -14),
            owner.trailingAnchor.constraint(
                lessThanOrEqualTo: button.leadingAnchor, constant: -10),
            photo.widthAnchor.constraint(equalToConstant: 22),
            photo.heightAnchor.constraint(equalToConstant: 22),
            name.leadingAnchor.constraint(equalTo: matches.leadingAnchor),
            name.bottomAnchor.constraint(equalTo: owner.topAnchor, constant: -5),
            name.trailingAnchor.constraint(equalTo: button.leadingAnchor, constant: -10),
            button.trailingAnchor.constraint(equalTo: picture.trailingAnchor, constant: -14),
            button.bottomAnchor.constraint(equalTo: picture.bottomAnchor, constant: -14),
            button.widthAnchor.constraint(equalToConstant: 46),
            button.heightAnchor.constraint(equalToConstant: 46),
            songs.topAnchor.constraint(equalTo: picture.bottomAnchor, constant: 8),
            songs.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            songs.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// `play`: one of the songs, or the playlist from its start.
    func show(_ card: FriendCard, play: @escaping (Song?) -> Void) {
        id = card.card.id
        self.play = play
        picture.show(card.card.coverUrl)
        name.text = card.card.title
        friend.text = card.card.subtitle
        photo.show(card.friendPhoto)
        photo.isHidden = card.friendPhoto == nil
        matches.attributedText = card.matches.map(Self.matches)
        for (index, row) in rows.enumerated() {
            row.show(index < card.songs.count ? card.songs[index] : nil)
        }
        showPlayback()
    }

    private static func matches(_ percent: UInt8) -> NSAttributedString {
        let text = NSMutableAttributedString(
            string: "\(percent)%",
            attributes: [.font: UIFont.rounded(15, .bold, style: .subheadline)])
        text.append(
            NSAttributedString(
                string: " · " + say("совпадение с вашим вкусом", "matches your taste"),
                attributes: [
                    .font: UIFont.rounded(13, .regular, style: .footnote),
                    .foregroundColor: UIColor.white.withAlphaComponent(0.85),
                ]))
        return text
    }

    func showPlayback() {
        button.follow(id)
        for row in rows { row.showPlayback() }
    }
}

/// A song on a friend's card. Not a control: a row of cards does not scroll
/// by a finger that came down on one.
private final class SongRow: UIView {
    static let height: CGFloat = 56

    var tapped: ((Song) -> Void)?
    private var song: Song?
    private let cover = Picture(side: 42, radius: 8)
    private let veil = PlayingVeil(tall: 18)
    private let name = UILabel()
    private let artist = UILabel()

    init() {
        super.init(frame: .zero)
        name.font = .rounded(15, .regular, style: .subheadline)
        artist.font = .rounded(12.75, .regular, style: .footnote)
        artist.textColor = .secondaryLabel
        let text = UIStackView(arrangedSubviews: [name, artist])
        text.axis = .vertical
        text.spacing = 1
        add(cover, text)
        cover.add(veil)
        veil.fill(cover)
        addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tap)))
        isAccessibilityElement = true
        accessibilityTraits = .button
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: Self.height),
            cover.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            cover.centerYAnchor.constraint(equalTo: centerYAnchor),
            cover.widthAnchor.constraint(equalToConstant: 42),
            cover.heightAnchor.constraint(equalToConstant: 42),
            text.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 11),
            text.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            text.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func tap() {
        if let song { tapped?(song) }
    }

    override func accessibilityActivate() -> Bool {
        tap()
        return song != nil
    }

    private func press(_ on: Bool) { backgroundColor = on ? .tertiarySystemFill : .clear }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesBegan(touches, with: event)
        press(true)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesEnded(touches, with: event)
        press(false)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesCancelled(touches, with: event)
        press(false)
    }

    func show(_ song: Song?) {
        self.song = song
        isHidden = song == nil
        cover.show(song?.coverUrl)
        name.text = song?.title
        artist.text = song?.artist
        accessibilityLabel = song.map { "\($0.title), \($0.artist)" }
    }

    func showPlayback() {
        let current = song != nil && Store.shared.now.song?.id == song?.id
        name.textColor = current ? Look.accent : .label
        veil.show(current, of: song?.id ?? "")
    }
}

/// A genre or a mood: VK's own picture, shaded under the name.
private final class TileCell: UICollectionViewCell, PlaybackCell {
    private let picture = Picture(side: 200, radius: 14)
    private let shade = ShadeView()
    private let button = PlayButton(points: 13)
    private let name = UILabel()
    private var id = ""
    private var play: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(14.5, .semibold, style: .subheadline)
        name.textColor = .white
        contentView.add(picture, button, name)
        // White on any picture, in a light theme too.
        button.overrideUserInterfaceStyle = .dark
        button.addAction(UIAction { [weak self] _ in self?.play?() }, for: .primaryActionTriggered)
        picture.fill(contentView)
        picture.add(shade)
        shade.fill(picture)
        NSLayoutConstraint.activate([
            button.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 10),
            button.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            button.widthAnchor.constraint(equalToConstant: 36),
            button.heightAnchor.constraint(equalToConstant: 36),
            name.leadingAnchor.constraint(equalTo: button.trailingAnchor, constant: 10),
            name.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            name.trailingAnchor.constraint(
                lessThanOrEqualTo: contentView.trailingAnchor, constant: -12),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ tile: Tile, play: @escaping () -> Void) {
        id = tile.id
        self.play = play
        name.text = tile.title
        picture.show(tile.imageUrl)
        showPlayback()
    }

    func showPlayback() { button.follow(id) }
}

/// Darkens the left of a picture, for white words to read on any.
private final class ShadeView: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    override init(frame: CGRect) {
        super.init(frame: frame)
        guard let layer = layer as? CAGradientLayer else { return }
        layer.startPoint = CGPoint(x: 0, y: 0.5)
        layer.endPoint = CGPoint(x: 1, y: 0.5)
        layer.colors = [0.6, 0.45, 0].map { UIColor.black.withAlphaComponent($0).cgColor }
        layer.locations = [0, 0.45, 0.85]
    }

    required init?(coder: NSCoder) { fatalError() }
}
