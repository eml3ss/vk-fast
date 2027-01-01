// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// The screen a card opens.
@MainActor
func screen(for card: Card) -> UIViewController {
    card.id.hasPrefix("artist:") || card.id.hasPrefix("artist-name:")
        ? ArtistController(card: card) : PageController(card: card)
}

/// A screen of one card.
@MainActor
protocol CardScreen: UIViewController {
    var card: Card { get }
}

/// An artist: the photo up to the top of the screen, the popular songs, the
/// releases and whoever is like them.
final class ArtistController: UIViewController, UICollectionViewDelegate, CardScreen {
    private enum Section: Hashable {
        case head, popular, liked, latest, albums, singles, featuring, related, tail
    }

    private enum Item: Hashable {
        case head, tail
        case song(Song)
        case liked(Card)
        case card(Section, Card)
    }

    let card: Card
    private var artist: Artist?
    private var followed: Bool?
    private var loading = false
    private var problem: String?
    private lazy var list = UICollectionView(frame: .zero, collectionViewLayout: layout())
    private lazy var items = source()
    private static let photoSide: CGFloat = 430
    private let photo = Picture(side: photoSide, radius: 0)
    private let shade = PhotoShade()
    private let barTitle = BarTitle()
    private var veil: TopVeil?

    init(card: Card) {
        self.card = card
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = card.title
        barTitle.set(card.title)
        navigationItem.titleView = barTitle
        navigationItem.largeTitleDisplayMode = .never
        view.backgroundColor = .systemBackground
        list.backgroundColor = .clear
        list.delegate = self
        list.alwaysBounceVertical = true
        veil = TopVeil(over: list)
        view.add(list)
        list.fill(view)
        setContentScrollView(list)
        // Behind the cells, and it moves with them.
        photo.isUserInteractionEnabled = false
        photo.layer.zPosition = -1
        photo.addSubview(shade)
        list.insertSubview(photo, at: 0)
        photo.show(card.coverUrl)
        let center = NotificationCenter.default
        center.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        center.addObserver(
            self, selector: #selector(pageChanged), name: .pageChanged, object: nil)
        fill()
        load()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        layPhoto()
        // The photo is clear up to the top; the blur comes with the name.
        veil?.start = nameGone
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isMovingFromParent { Store.shared.core.closeArtist(id: card.id) }
    }

    // MARK: Loading

    private func load() {
        guard !loading else { return }
        loading = true
        problem = nil
        fill()
        Task { [weak self, id = card.id] in
            do {
                let found = try await Store.shared.core.openArtist(id: id)
                self?.loading = false
                self?.show(found)
            } catch {
                guard let self else { return }
                self.loading = false
                if case Failure.SignedOut = error {
                    return Store.shared.report(error, over: self)
                }
                self.problem = error.text
                self.fill()
            }
        }
        loadFollowed()
    }

    /// More of the page came, or the library changed.
    @objc private func pageChanged(_ note: Notification) {
        let id = note.object as? String
        guard id == card.id || id == LibraryController.id, artist != nil || id == card.id,
            let now = Store.shared.core.artist(id: card.id)
        else { return }
        show(now)
    }

    private func show(_ new: Artist) {
        guard new != artist || problem != nil || !loading else { return }
        artist = new
        title = new.name
        barTitle.set(new.name)
        if let address = new.photoUrl, address != photo.address {
            Task { [weak self] in
                // The one that is shown stays until the better one is here.
                _ = await Pictures.shared.load(address, side: Self.photoSide)
                self?.photo.show(address)
            }
        }
        fill()
    }

    private func loadFollowed() {
        Task { [weak self, id = card.id] in
            // Without the answer there is no button to press.
            let answer = try? await Store.shared.core.artistFollowed(id: id)
            self?.followed = answer
            self?.showHead()
        }
    }

    private func toggleFollow() {
        guard let old = followed else { return }
        buzz(.light)
        followed = !old
        showHead()
        Task { [weak self, id = card.id] in
            do {
                try await Store.shared.core.followArtist(id: id, follow: !old)
                Store.shared.loadShelves(over: nil)
            } catch {
                self?.followed = old
                self?.showHead()
                Store.shared.report(error, over: self)
            }
        }
    }

    // MARK: What is shown

    private func fill() {
        var shown = NSDiffableDataSourceSnapshot<Section, Item>()
        shown.appendSections([.head])
        shown.appendItems([.head])
        func add(_ section: Section, _ new: [Item]) {
            guard !new.isEmpty else { return }
            shown.appendSections([section])
            var seen = Set<Item>()
            shown.appendItems(new.filter { seen.insert($0).inserted })
        }
        if let artist {
            add(.popular, artist.songs.map { .song($0) })
            add(.liked, artist.liked.map { [.liked($0)] } ?? [])
            add(.latest, artist.latest.map { .card(.latest, $0) })
            // A row shows the newest; the heading leads to all of them.
            add(.albums, artist.albums.prefix(12).map { .card(.albums, $0) })
            add(.singles, artist.singles.prefix(12).map { .card(.singles, $0) })
            add(.featuring, artist.featuring.prefix(12).map { .card(.featuring, $0) })
            add(.related, artist.related.map { .card(.related, $0) })
        }
        if loading || trouble != nil { add(.tail, [.tail]) }
        items.apply(shown, animatingDifferences: false)
        for place in list.indexPathsForVisibleItems {
            (list.cellForItem(at: place) as? TailCell)?.state.show(trouble)
        }
        // Headings that came before their lists grew lead nowhere yet.
        for view in list.visibleSupplementaryViews(
            ofKind: UICollectionView.elementKindSectionHeader)
        {
            guard let header = view as? SectionHeader,
                let section = header.section as? Section
            else { continue }
            dress(header, section)
        }
        showHead()
        showPlayback()
    }

    private var trouble: String? { loading ? nil : problem ?? artist?.problem }

    private func name(of section: Section) -> String {
        switch section {
        case .head, .liked, .tail: ""
        case .popular: say("Популярное", "Popular")
        case .latest: say("Последние релизы", "Latest releases")
        case .albums: say("Альбомы", "Albums")
        case .singles: say("Синглы и EP", "Singles & EPs")
        case .featuring: say("Участие в релизах", "Appears on")
        case .related: say("Похожие исполнители", "Similar artists")
        }
    }

    private func dress(_ header: SectionHeader, _ section: Section) {
        header.section = section
        header.show(name(of: section), open: opening(section))
    }

    /// Where a heading leads, if there is more than the row shows.
    private func opening(_ section: Section) -> (() -> Void)? {
        guard let artist else { return nil }
        func grid(_ cards: KeyPath<Artist, [Card]>) -> (() -> Void)? {
            guard artist[keyPath: cards].count > 2 else { return nil }
            return { [weak self] in
                guard let self, let artist = self.artist else { return }
                self.navigationController?.pushViewController(
                    ReleasesController(
                        self.name(of: section), of: artist, cards), animated: true)
            }
        }
        switch section {
        case .popular:
            return artist.popular.map { card in
                { [weak self] in self?.open(card) }
            }
        case .albums: return grid(\.albums)
        case .singles: return grid(\.singles)
        case .featuring: return grid(\.featuring)
        default: return nil
        }
    }

    private func source() -> UICollectionViewDiffableDataSource<Section, Item> {
        let head = UICollectionView.CellRegistration<ArtistHeadCell, Void> {
            [weak self] cell, _, _ in
            guard let self else { return }
            cell.play = { [weak self] in
                guard let self else { return }
                Store.shared.play(.page(self.card.id), over: self)
            }
            cell.mix = { [weak self] in
                guard let self, let mix = self.artist?.mix else { return }
                Store.shared.play(.mix(mix), over: self)
            }
            cell.follow = { [weak self] in self?.toggleFollow() }
            cell.shuffle = { [weak self] in
                guard let self else { return }
                Store.shared.shuffle(page: self.card.id, over: self)
            }
            cell.share = { [weak self] from in self?.share(from: from) }
            self.show(head: cell)
        }
        let song = UICollectionView.CellRegistration<SongTile, Song> { [weak self] cell, _, song in
            cell.face.show(song) { [weak self] in
                guard let self else { return }
                Store.shared.showActions(.page(id: self.card.id, song: song.id), over: self)
            }
        }
        let liked = UICollectionView.CellRegistration<LikedCell, Card> { cell, _, card in
            cell.show(card)
        }
        let cover = UICollectionView.CellRegistration<CoverCell, Card> { [weak self] cell, _, card in
            cell.show(card) { Store.shared.play(.page(card.id), over: self) }
        }
        let person = UICollectionView.CellRegistration<PersonCell, Card> { cell, _, card in
            cell.show(card)
        }
        let tail = UICollectionView.CellRegistration<TailCell, Void> { [weak self] cell, _, _ in
            cell.again = { [weak self] in self?.load() }
            cell.state.show(self?.trouble)
        }
        let source = UICollectionViewDiffableDataSource<Section, Item>(collectionView: list) {
            list, place, item in
            switch item {
            case .head: list.dequeueConfiguredReusableCell(using: head, for: place, item: ())
            case .tail: list.dequeueConfiguredReusableCell(using: tail, for: place, item: ())
            case .song(let item):
                list.dequeueConfiguredReusableCell(using: song, for: place, item: item)
            case .liked(let item):
                list.dequeueConfiguredReusableCell(using: liked, for: place, item: item)
            case .card(.related, let item):
                list.dequeueConfiguredReusableCell(using: person, for: place, item: item)
            case .card(_, let item):
                list.dequeueConfiguredReusableCell(using: cover, for: place, item: item)
            }
        }
        let header = UICollectionView.SupplementaryRegistration<SectionHeader>(
            elementKind: UICollectionView.elementKindSectionHeader
        ) { [weak self] header, _, place in
            guard let self, let section = self.items.sectionIdentifier(for: place.section) else {
                return
            }
            self.dress(header, section)
        }
        source.supplementaryViewProvider = { list, _, place in
            list.dequeueConfiguredReusableSupplementary(using: header, for: place)
        }
        return source
    }

    /// Of the photo below the bar.
    private func headHeight(_ width: CGFloat) -> CGFloat { min(width * 0.74, 420) }

    private func layout() -> UICollectionViewLayout {
        UICollectionViewCompositionalLayout { [weak self] index, room in
            guard let self, let section = self.items.sectionIdentifier(for: index) else {
                return nil
            }
            let width = room.container.effectiveContentSize.width
            switch section {
            case .head: return Self.line(height: self.headHeight(width), bottom: 0)
            case .popular:
                let rows = min(3, self.artist?.songs.count ?? 3)
                // The next column looks in from the edge.
                return HomeController.row(
                    width: width - 2 * Look.margin - (rows == 3 ? 20 : 0),
                    height: SongCell.height, rows: rows, gap: 0, between: 12)
            case .liked: return Self.line(height: 66, bottom: 0, top: 14)
            case .tail: return Self.line(height: 150, bottom: 0)
            case .related:
                return HomeController.row(
                    width: PersonCell.side, height: PersonCell.side + 32)
            case .latest, .albums, .singles, .featuring:
                return HomeController.row(width: CoverCell.side, height: CoverCell.side + 62)
            }
        }
    }

    private static func line(height: CGFloat, bottom: CGFloat, top: CGFloat = 0)
        -> NSCollectionLayoutSection
    {
        let size = NSCollectionLayoutSize(
            widthDimension: .fractionalWidth(1), heightDimension: .absolute(height))
        let group = NSCollectionLayoutGroup.horizontal(
            layoutSize: size, subitems: [NSCollectionLayoutItem(layoutSize: size)])
        let section = NSCollectionLayoutSection(group: group)
        section.contentInsets = .init(top: top, leading: 0, bottom: bottom, trailing: 0)
        return section
    }

    // MARK: The head

    private func showHead() {
        for case let cell as ArtistHeadCell in list.visibleCells { show(head: cell) }
    }

    private func show(head: ArtistHeadCell) {
        head.show(
            name: artist?.name ?? card.title, page: card.id, ready: artist?.songs.isEmpty == false,
            mix: artist?.mix, link: artist?.link != nil, followed: followed)
    }

    /// How far the page goes up for the bar to take the name over.
    private var nameGone: CGFloat { headHeight(list.bounds.width) - 96 }

    /// Up under the bar, and larger as the page is pulled down.
    private func layPhoto() {
        let inset = list.adjustedContentInset.top
        let pulled = max(0, -(list.contentOffset.y + inset))
        let head = headHeight(list.bounds.width)
        let place = CGRect(
            x: 0, y: -inset - pulled, width: list.bounds.width, height: inset + head + pulled)
        if photo.frame != place {
            photo.frame = place
            shade.frame = photo.bounds
        }
    }

    func scrollViewDidScroll(_ scroll: UIScrollView) {
        layPhoto()
        barTitle.show(
            scroll.contentOffset.y + scroll.adjustedContentInset.top, from: nameGone)
    }

    private func share(from view: UIView) {
        guard let link = artist?.link.flatMap(URL.init) else { return }
        let sheet = UIActivityViewController(activityItems: [link], applicationActivities: nil)
        sheet.popoverPresentationController?.sourceView = view
        present(sheet, animated: true)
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

    func collectionView(
        _ list: UICollectionView, shouldHighlightItemAt place: IndexPath
    ) -> Bool {
        switch items.itemIdentifier(for: place) {
        case .head, .tail, nil: false
        case .song(let song): !song.unavailable
        default: true
        }
    }

    func collectionView(_ list: UICollectionView, didSelectItemAt place: IndexPath) {
        list.deselectItem(at: place, animated: true)
        switch items.itemIdentifier(for: place) {
        case .song(let song): play(song)
        case .liked(let card): open(card)
        case .card(.related, let card): open(card)
        case .card(_, let card): open(card, from: place)
        case .head, .tail, nil: break
        }
    }

    private func play(_ song: Song) {
        guard !song.unavailable else { return }
        let now = Store.shared.now
        if now.song?.id == song.id, now.from == card.id {
            Store.shared.toggle()
            return
        }
        guard let index = artist?.songs.firstIndex(where: { $0.id == song.id }) else { return }
        SystemControls.shared.activate()
        Store.shared.core.playFrom(id: card.id, index: UInt32(index))
    }

    private func open(_ card: Card, from place: IndexPath? = nil) {
        let page = screen(for: card)
        if let place {
            page.preferredTransition = .zoom { [weak self] _ in
                (self?.list.cellForItem(at: place) as? CoverCell)?.cover
            }
        }
        navigationController?.pushViewController(page, animated: true)
    }
}

/// All albums, or all singles, of an artist.
final class ReleasesController: UICollectionViewController {
    private let artist: String
    private let pick: KeyPath<Artist, [Card]>
    private var cards: [Card]
    private var veil: TopVeil?

    init(_ name: String, of artist: Artist, _ pick: KeyPath<Artist, [Card]>) {
        self.artist = artist.id
        self.pick = pick
        cards = artist[keyPath: pick]
        super.init(
            collectionViewLayout: UICollectionViewCompositionalLayout { _, room in
                let gap: CGFloat = 12
                let width = room.container.effectiveContentSize.width - 2 * Look.margin
                let count = max(2, Int((width + gap) / (CoverCell.side + gap)))
                let side = (width - gap * CGFloat(count - 1)) / CGFloat(count)
                let group = NSCollectionLayoutGroup.horizontal(
                    layoutSize: .init(
                        widthDimension: .fractionalWidth(1), heightDimension: .absolute(side + 62)),
                    repeatingSubitem: NSCollectionLayoutItem(
                        layoutSize: .init(
                            widthDimension: .absolute(side), heightDimension: .fractionalHeight(1))),
                    count: count)
                group.interItemSpacing = .fixed(gap)
                let section = NSCollectionLayoutSection(group: group)
                section.interGroupSpacing = 8
                section.contentInsets = .init(
                    top: 8, leading: Look.margin, bottom: 16, trailing: Look.margin)
                return section
            })
        title = name
    }

    required init?(coder: NSCoder) { fatalError() }

    private lazy var cell = UICollectionView.CellRegistration<CoverCell, Card> {
        [weak self] cell, _, card in
        cell.show(card) { Store.shared.play(.page(card.id), over: self) }
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        navigationItem.largeTitleDisplayMode = .never
        collectionView.backgroundColor = .systemBackground
        veil = TopVeil(over: collectionView)
        // Made before the first cell is asked for, as the system wants it.
        _ = cell
        let center = NotificationCenter.default
        center.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        center.addObserver(
            self, selector: #selector(pageChanged), name: .pageChanged, object: nil)
    }

    /// The rest of the releases comes while the first are looked through.
    @objc private func pageChanged(_ note: Notification) {
        guard note.object as? String == artist,
            let new = Store.shared.core.artist(id: artist)?[keyPath: pick], new != cards
        else { return }
        cards = new
        collectionView.reloadData()
    }

    @objc private func showPlayback() {
        for cell in collectionView.visibleCells { (cell as? PlaybackCell)?.showPlayback() }
    }

    override func collectionView(
        _ list: UICollectionView, numberOfItemsInSection section: Int
    ) -> Int { cards.count }

    override func collectionView(
        _ list: UICollectionView, cellForItemAt place: IndexPath
    ) -> UICollectionViewCell {
        list.dequeueConfiguredReusableCell(using: cell, for: place, item: cards[place.item])
    }

    override func collectionView(_ list: UICollectionView, didSelectItemAt place: IndexPath) {
        list.deselectItem(at: place, animated: true)
        let page = screen(for: cards[place.item])
        page.preferredTransition = .zoom { [weak self] _ in
            (self?.collectionView.cellForItem(at: place) as? CoverCell)?.cover
        }
        navigationController?.pushViewController(page, animated: true)
    }
}

/// Dark at the foot of the photo, for the white name and the buttons to read on
/// any, and a little under the clock.
private final class PhotoShade: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    override init(frame: CGRect) {
        super.init(frame: frame)
        guard let layer = layer as? CAGradientLayer else { return }
        let steps: [(place: Double, dark: CGFloat)] = [
            (0, 0.5), (0.12, 0.3), (0.24, 0), (0.36, 0), (0.48, 0.14), (0.6, 0.42), (0.72, 0.68),
            (0.84, 0.82), (1, 0.9),
        ]
        layer.colors = steps.map { UIColor.black.withAlphaComponent($0.dark).cgColor }
        layer.locations = steps.map { NSNumber(value: $0.place) }
    }

    required init?(coder: NSCoder) { fatalError() }
}

/// The name and the buttons at the foot of the photo.
private final class ArtistHeadCell: UICollectionViewCell, PlaybackCell {
    var play: (() -> Void)?
    var mix: (() -> Void)?
    var follow: (() -> Void)?
    var shuffle: (() -> Void)?
    var share: ((UIView) -> Void)?

    private let name = UILabel()
    private let button = PlayButton(points: 21, accent: true)
    private let followChip = UIButton(configuration: .clearGlass())
    private let shuffleChip = UIButton(configuration: .clearGlass())
    private let mixChip = UIButton(configuration: .clearGlass())
    private let shareChip = UIButton(configuration: .clearGlass())
    private var page = ""
    private var mixId: String?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.overrideUserInterfaceStyle = .dark
        name.font = .rounded(34, .bold, style: .largeTitle)
        name.textColor = .white
        name.numberOfLines = 2
        name.adjustsFontSizeToFitWidth = true
        name.minimumScaleFactor = 0.6
        name.accessibilityTraits = .header
        button.addAction(
            UIAction { [weak self] _ in
                buzz(.medium)
                self?.play?()
            }, for: .primaryActionTriggered)
        followChip.addAction(
            UIAction { [weak self] _ in self?.follow?() }, for: .primaryActionTriggered)
        shuffleChip.addAction(
            UIAction { [weak self] _ in
                buzz(.medium)
                self?.shuffle?()
            }, for: .primaryActionTriggered)
        mixChip.addAction(
            UIAction { [weak self] _ in
                buzz(.light)
                self?.mix?()
            }, for: .primaryActionTriggered)
        shareChip.addAction(
            UIAction { [weak self] _ in
                if let self { self.share?(self.shareChip) }
            }, for: .primaryActionTriggered)
        for chip in [followChip, shuffleChip, mixChip, shareChip] {
            chip.configuration?.cornerStyle = .capsule
            chip.configuration?.baseForegroundColor = .white
            chip.configuration?.imagePadding = 6
            chip.configuration?.contentInsets = .init(top: 0, leading: 14, bottom: 0, trailing: 14)
            chip.configuration?.preferredSymbolConfigurationForImage = .init(
                pointSize: 13, weight: .semibold)
            chip.configuration?.titleTextAttributesTransformer = .init { old in
                var new = old
                new.font = .rounded(15, .medium, style: .subheadline)
                return new
            }
        }
        shuffleChip.configuration?.title = say("Перемешать", "Shuffle")
        shuffleChip.configuration?.image = UIImage(systemName: "shuffle")
        shareChip.configuration?.title = say("Поделиться", "Share")
        shareChip.configuration?.image = UIImage(systemName: "square.and.arrow.up")
        let chips = UIStackView(arrangedSubviews: [followChip, shuffleChip, mixChip, shareChip])
        chips.spacing = 8
        let strip = Strip()
        strip.showsHorizontalScrollIndicator = false
        strip.contentInsetAdjustmentBehavior = .never
        strip.clipsToBounds = false
        strip.add(chips)
        contentView.add(name, button, strip)
        NSLayoutConstraint.activate([
            strip.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            strip.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            strip.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -16),
            strip.heightAnchor.constraint(equalToConstant: 38),
            chips.topAnchor.constraint(equalTo: strip.contentLayoutGuide.topAnchor),
            chips.bottomAnchor.constraint(equalTo: strip.contentLayoutGuide.bottomAnchor),
            chips.leadingAnchor.constraint(
                equalTo: strip.contentLayoutGuide.leadingAnchor, constant: Look.margin),
            chips.trailingAnchor.constraint(
                equalTo: strip.contentLayoutGuide.trailingAnchor, constant: -Look.margin),
            chips.heightAnchor.constraint(equalTo: strip.frameLayoutGuide.heightAnchor),
            button.trailingAnchor.constraint(
                equalTo: contentView.trailingAnchor, constant: -Look.margin),
            button.bottomAnchor.constraint(equalTo: strip.topAnchor, constant: -14),
            button.widthAnchor.constraint(equalToConstant: 54),
            button.heightAnchor.constraint(equalToConstant: 54),
            name.leadingAnchor.constraint(
                equalTo: contentView.leadingAnchor, constant: Look.margin),
            name.trailingAnchor.constraint(
                lessThanOrEqualTo: button.leadingAnchor, constant: -12),
            name.bottomAnchor.constraint(equalTo: strip.topAnchor, constant: -16),
            name.topAnchor.constraint(greaterThanOrEqualTo: contentView.topAnchor, constant: 8),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(
        name text: String, page: String, ready: Bool, mix: String?, link: Bool, followed: Bool?
    ) {
        name.text = text
        self.page = page
        mixId = mix
        button.isEnabled = ready
        shuffleChip.isEnabled = ready
        mixChip.isHidden = mix == nil
        shareChip.isHidden = !link
        followChip.isHidden = followed == nil
        followChip.configuration?.title =
            followed == true ? say("Вы подписаны", "Following") : say("Подписаться", "Follow")
        followChip.configuration?.image = UIImage(
            systemName: followed == true ? "checkmark" : "plus")
        showPlayback()
    }

    func showPlayback() {
        button.follow(page)
        guard let mixId else { return }
        let sign = PlayButton.sign(of: mixId)
        mixChip.configuration?.showsActivityIndicator = sign == .loading
        mixChip.configuration?.title =
            sign == .pause
            ? say("Пауза", "Pause") : say("Микс по исполнителю", "Mix by artist")
        mixChip.configuration?.image =
            sign == .loading
            ? nil
            : UIImage(
                systemName: sign == .pause ? "pause.fill" : "dot.radiowaves.left.and.right")
    }
}

/// A song in a row that scrolls aside.
private final class SongTile: UICollectionViewCell, PlaybackCell {
    let face = SongFace(margin: 0)

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.add(face)
        face.fill(contentView)
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet {
            UIView.animate(withDuration: 0.15, delay: 0, options: .allowUserInteraction) {
                self.face.alpha = self.isHighlighted ? 0.5 : self.face.strength
            }
        }
    }

    func showPlayback() { face.showPlayback() }
}

/// The way to the listener's own songs by the artist.
private final class LikedCell: UICollectionViewCell, PlaybackCell {
    private let photo = Picture(side: 50, radius: 25)
    private let name = UILabel()
    private let about = UILabel()
    private var id = ""

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(15.5, .semibold, style: .body)
        about.font = .rounded(12.75, .regular, style: .footnote)
        about.textColor = .secondaryLabel
        let text = UIStackView(arrangedSubviews: [name, about])
        text.axis = .vertical
        text.spacing = 2
        let heart = UIImageView(image: UIImage(systemName: "heart.circle.fill"))
        heart.preferredSymbolConfiguration = .init(paletteColors: [.white, .systemPink])
        heart.contentMode = .scaleAspectFit
        let way = UIImageView(image: UIImage(systemName: "chevron.right"))
        way.preferredSymbolConfiguration = .init(pointSize: 13, weight: .semibold)
        way.tintColor = .tertiaryLabel
        contentView.add(photo, heart, text, way)
        NSLayoutConstraint.activate([
            photo.leadingAnchor.constraint(
                equalTo: contentView.leadingAnchor, constant: Look.margin),
            photo.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            photo.widthAnchor.constraint(equalToConstant: 50),
            photo.heightAnchor.constraint(equalToConstant: 50),
            heart.trailingAnchor.constraint(equalTo: photo.trailingAnchor, constant: 3),
            heart.bottomAnchor.constraint(equalTo: photo.bottomAnchor, constant: 2),
            heart.widthAnchor.constraint(equalToConstant: 20),
            heart.heightAnchor.constraint(equalToConstant: 20),
            text.leadingAnchor.constraint(equalTo: photo.trailingAnchor, constant: 12),
            text.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            text.trailingAnchor.constraint(lessThanOrEqualTo: way.leadingAnchor, constant: -10),
            way.trailingAnchor.constraint(
                equalTo: contentView.trailingAnchor, constant: -Look.margin),
            way.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { contentView.alpha = isHighlighted ? 0.5 : 1 }
    }

    func show(_ card: Card) {
        id = card.id
        photo.show(card.coverUrl)
        name.text = card.title
        about.text = card.subtitle
        showPlayback()
    }

    func showPlayback() {
        name.textColor = Store.shared.now.from == id ? Look.accent : .label
    }
}

/// An artist like this one.
private final class PersonCell: UICollectionViewCell {
    static let side: CGFloat = 116

    private let photo = Picture(side: side, radius: side / 2)
    private let name = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(14, .medium, style: .subheadline)
        name.textAlignment = .center
        contentView.add(photo, name)
        NSLayoutConstraint.activate([
            photo.topAnchor.constraint(equalTo: contentView.topAnchor),
            photo.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            photo.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            photo.heightAnchor.constraint(equalTo: photo.widthAnchor),
            name.topAnchor.constraint(equalTo: photo.bottomAnchor, constant: 8),
            name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            name.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { contentView.alpha = isHighlighted ? 0.6 : 1 }
    }

    func show(_ card: Card) {
        photo.show(card.coverUrl)
        name.text = card.title
    }
}

/// The rest is on its way, or why it is not.
private final class TailCell: UICollectionViewCell {
    var again: (() -> Void)?
    private(set) lazy var state = StateView { [weak self] in self?.again?() }

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.add(state)
        NSLayoutConstraint.activate([
            state.centerXAnchor.constraint(equalTo: contentView.centerXAnchor),
            state.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            state.widthAnchor.constraint(equalTo: contentView.widthAnchor, constant: -64),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }
}
