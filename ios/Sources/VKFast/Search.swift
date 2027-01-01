// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// The search of its own tab: what was looked for lately and what others look
/// for, suggestions while typing, and what is found.
final class SearchController: UIViewController, UICollectionViewDelegate,
    UISearchResultsUpdating, UISearchBarDelegate
{
    private enum Section: Hashable {
        case chips, history, popular, hints, tail
        case found(FoundKind)
    }

    private enum Item: Hashable {
        case chips, tail
        case query(Section, String)
        case song(Song)
        case card(FoundKind, Card)
        case words(FoundWords)
    }

    private static let kinds: [FoundKind] = [.songs, .artists, .albums, .playlists, .lyrics]
    /// Of each kind where all of them stand together.
    private static let few = 12

    private let search = UISearchController(searchResultsController: nil)
    private lazy var list = UICollectionView(frame: .zero, collectionViewLayout: layout())
    private lazy var items = source()
    private var veil: TopVeil?

    private var popular: [String] = []
    private var hints: [String] = []
    private var hinting: Task<Void, Never>?
    /// What the results are for; they show while it stands in the field.
    private var query: String?
    private var found: Found?
    private var loading = false
    private var problem: String?
    /// Only these are shown; none: some of each.
    private var kind: FoundKind?
    private var loadingMore = false

    private var text: String {
        (search.searchBar.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var showsResults: Bool { query != nil && text == query }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Поиск", "Search")
        view.backgroundColor = .systemBackground
        search.searchResultsUpdater = self
        search.searchBar.delegate = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = say("Треки, альбомы, артисты", "Tracks, albums, artists")
        search.searchBar.autocorrectionType = .no
        navigationItem.searchController = search
        definesPresentationContext = true
        list.backgroundColor = .clear
        list.delegate = self
        list.alwaysBounceVertical = true
        list.keyboardDismissMode = .onDrag
        view.add(list)
        list.fill(view)
        setContentScrollView(list)
        veil = TopVeil(over: list)
        // No title stands there while the field is open.
        veil?.room = 14
        let center = NotificationCenter.default
        center.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        center.addObserver(
            self, selector: #selector(pageChanged), name: .pageChanged, object: nil)
        center.addObserver(
            self, selector: #selector(keyboardMoves),
            name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
        fill()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        if popular.isEmpty { loadPopular() }
    }

    /// The last rows come out from under the keyboard.
    @objc private func keyboardMoves(_ note: Notification) {
        guard let window = view.window,
            let place = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
        else { return }
        let keyboard = window.convert(place, from: window.screen.coordinateSpace)
        let hidden = max(0, view.bounds.maxY - view.convert(keyboard, from: window).minY)
        let inset = hidden > 0 ? max(0, hidden - view.safeAreaInsets.bottom) + 64 : 0
        list.contentInset.bottom = inset
        list.verticalScrollIndicatorInsets.bottom = inset
    }

    // MARK: Typing

    func updateSearchResults(for search: UISearchController) {
        let text = text
        hinting?.cancel()
        if !text.isEmpty, text != query {
            hinting = Task { [weak self] in
                // Not for every letter: VK takes three questions a second.
                try? await Task.sleep(for: .milliseconds(280))
                guard !Task.isCancelled,
                    let new = try? await Store.shared.core.searchHints(query: text),
                    !Task.isCancelled, let self, self.text == text
                else { return }
                self.hints = new
                self.fill()
            }
        } else if text.isEmpty {
            hints = []
        }
        fill()
    }

    func searchBarSearchButtonClicked(_ bar: UISearchBar) {
        if !text.isEmpty { look(for: text) }
    }

    private func loadPopular() {
        Task { [weak self] in
            // The page does without them.
            guard let new = try? await Store.shared.core.popularSearches() else { return }
            self?.popular = new
            self?.fill()
        }
    }

    private func look(for new: String) {
        hinting?.cancel()
        // First: setting the field asks for what to show.
        query = new
        search.searchBar.text = new
        search.searchBar.resignFirstResponder()
        Store.shared.rememberSearch(new)
        kind = nil
        found = Store.shared.core.found(query: new)
        load()
        list.setContentOffset(
            CGPoint(x: 0, y: -list.adjustedContentInset.top), animated: false)
    }

    private func load() {
        guard let query else { return }
        loading = true
        problem = nil
        fill()
        Task { [weak self] in
            do {
                let new = try await Store.shared.core.search(query: query)
                guard let self, self.query == query else { return }
                self.loading = false
                self.found = new
            } catch {
                guard let self, self.query == query else { return }
                self.loading = false
                if case Failure.SignedOut = error {
                    return Store.shared.report(error, over: self)
                }
                self.problem = error.text
            }
            self?.fill()
        }
    }

    /// The songs and the artists are here before the rest.
    @objc private func pageChanged(_ note: Notification) {
        guard let query, note.object as? String == "search:\(query)",
            let new = Store.shared.core.found(query: query)
        else { return }
        found = new
        fill()
    }

    private func loadMore() {
        guard let query, let kind, !loading, !loadingMore, found?.more.contains(kind) == true
        else { return }
        loadingMore = true
        Task { [weak self] in
            let new = try? await Store.shared.core.searchMore(query: query, kind: kind)
            guard let self else { return }
            self.loadingMore = false
            guard let new, self.query == query else { return }
            self.found = new
            self.fill()
        }
    }

    // MARK: What is shown

    private func count(_ kind: FoundKind) -> Int {
        guard let found else { return 0 }
        return switch kind {
        case .songs: found.songs.count
        case .artists: found.artists.count
        case .albums: found.albums.count
        case .playlists: found.playlists.count
        case .lyrics: found.words.count
        }
    }

    private func entries(_ kind: FoundKind) -> [Item] {
        guard let found else { return [] }
        return switch kind {
        case .songs: found.songs.map { .song($0) }
        case .artists: found.artists.map { .card(kind, $0) }
        case .albums: found.albums.map { .card(kind, $0) }
        case .playlists: found.playlists.map { .card(kind, $0) }
        case .lyrics: found.words.map { .words($0) }
        }
    }

    private func fill() {
        guard isViewLoaded else { return }
        var shown = NSDiffableDataSourceSnapshot<Section, Item>()
        func add(_ section: Section, _ new: [Item]) {
            guard !new.isEmpty else { return }
            shown.appendSections([section])
            var seen = Set<Item>()
            shown.appendItems(new.filter { seen.insert($0).inserted })
        }
        if showsResults {
            add(.chips, [.chips])
            if let kind {
                add(.found(kind), entries(kind))
            } else {
                for kind in Self.kinds {
                    let most = kind == .lyrics ? 3 : Self.few
                    add(.found(kind), Array(entries(kind).prefix(most)))
                }
            }
            let empty = (kind.map { [$0] } ?? Self.kinds).allSatisfy { count($0) == 0 }
            let goesOn = kind.map { found?.more.contains($0) == true } ?? false
            if loading || problem != nil || empty || goesOn { add(.tail, [.tail]) }
        } else if text.isEmpty {
            add(.history, Store.shared.searches.map { .query(.history, $0) })
            add(.popular, popular.prefix(10).map { .query(.popular, $0) })
        } else {
            add(.hints, hints.map { .query(.hints, $0) })
        }
        items.apply(shown, animatingDifferences: false)
        for cell in list.visibleCells {
            if let cell = cell as? TailCell { show(tail: cell) }
            if let cell = cell as? ChipsCell { cell.show(kind) }
        }
        for view in list.visibleSupplementaryViews(
            ofKind: UICollectionView.elementKindSectionHeader)
        {
            guard let header = view as? SectionHeader,
                let section = header.section as? Section
            else { continue }
            dress(header, section)
        }
        showPlayback()
        // A kind VK found none of at first may have some further on.
        if let kind, showsResults, count(kind) == 0 { loadMore() }
    }

    private func show(tail: TailCell) {
        let waits = loading || kind.map { found?.more.contains($0) == true } ?? false
        if let problem {
            tail.state.show(problem)
        } else if waits {
            tail.state.show(nil)
        } else {
            tail.state.tell(say("Ничего не нашлось", "Nothing found"))
        }
    }

    private func name(of kind: FoundKind) -> String {
        switch kind {
        case .songs: say("Треки", "Tracks")
        case .artists: say("Исполнители", "Artists")
        case .albums: say("Альбомы", "Albums")
        case .playlists: say("Плейлисты", "Playlists")
        case .lyrics: say("Найдено в тексте", "Found in lyrics")
        }
    }

    private func dress(_ header: SectionHeader, _ section: Section) {
        header.section = section
        switch section {
        case .history:
            header.show(
                say("Недавние запросы", "Recent searches"),
                action: (
                    say("Очистить", "Clear"),
                    { [weak self] in
                        Store.shared.forgetSearches()
                        self?.fill()
                    }
                ))
        case .popular: header.show(say("Популярные запросы", "Popular searches"))
        case .found(let kind):
            let shown = items.snapshot().numberOfItems(inSection: section)
            let more = count(kind) > shown || found?.more.contains(kind) == true
            header.show(name(of: kind), open: more ? { [weak self] in self?.choose(kind) } : nil)
        case .chips, .hints, .tail: header.show("")
        }
    }

    private func choose(_ new: FoundKind?) {
        guard new != kind else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        kind = new
        fill()
        list.setContentOffset(
            CGPoint(x: 0, y: -list.adjustedContentInset.top), animated: false)
    }

    private func source() -> UICollectionViewDiffableDataSource<Section, Item> {
        let chips = UICollectionView.CellRegistration<ChipsCell, Void> { [weak self] cell, _, _ in
            cell.choose = { self?.choose($0) }
            cell.show(self?.kind)
        }
        let line = UICollectionView.CellRegistration<QueryCell, Item> { [weak self] cell, _, item in
            guard case .query(let section, let text) = item else { return }
            cell.show(
                text,
                symbol: section == .history
                    ? "clock" : section == .popular ? "chart.line.uptrend.xyaxis" : "magnifyingglass",
                remove: section != .history
                    ? nil
                    : {
                        Store.shared.forgetSearch(text)
                        self?.fill()
                    })
        }
        let song = UICollectionView.CellRegistration<SongTile, Song> { [weak self] cell, _, song in
            cell.face.show(song) { [weak self] in
                guard let self, let page = self.found?.songsPage else { return }
                Store.shared.showActions(.page(id: page, song: song.id), over: self)
            }
        }
        let words = UICollectionView.CellRegistration<WordsCell, FoundWords> {
            [weak self] cell, _, found in
            cell.show(found) { [weak self] in
                guard let self, let page = self.found?.wordsPage else { return }
                Store.shared.showActions(.page(id: page, song: found.song.id), over: self)
            }
        }
        let cover = UICollectionView.CellRegistration<CoverCell, Card> { [weak self] cell, _, card in
            cell.show(card) { Store.shared.play(.page(card.id), over: self) }
        }
        let person = UICollectionView.CellRegistration<PersonCell, Card> { cell, _, card in
            cell.show(card)
        }
        let tail = UICollectionView.CellRegistration<TailCell, Void> { [weak self] cell, _, _ in
            cell.again = { [weak self] in self?.load() }
            self?.show(tail: cell)
        }
        let source = UICollectionViewDiffableDataSource<Section, Item>(collectionView: list) {
            list, place, item in
            switch item {
            case .chips: list.dequeueConfiguredReusableCell(using: chips, for: place, item: ())
            case .tail: list.dequeueConfiguredReusableCell(using: tail, for: place, item: ())
            case .query: list.dequeueConfiguredReusableCell(using: line, for: place, item: item)
            case .song(let item):
                list.dequeueConfiguredReusableCell(using: song, for: place, item: item)
            case .words(let item):
                list.dequeueConfiguredReusableCell(using: words, for: place, item: item)
            case .card(.artists, let item):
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

    // MARK: Layout

    private func layout() -> UICollectionViewLayout {
        UICollectionViewCompositionalLayout { [weak self] index, room in
            guard let self, let section = self.items.sectionIdentifier(for: index) else {
                return nil
            }
            let width = room.container.effectiveContentSize.width
            switch section {
            case .chips: return Self.lines(height: 52, side: 0)
            case .tail: return Self.lines(height: 150, side: 0)
            case .hints: return Self.lines(height: QueryCell.height, side: 0)
            case .history, .popular:
                return Self.lines(height: QueryCell.height, side: 0, named: true)
            case .found(let kind):
                return self.kind == nil
                    ? Self.row(of: kind, width: width, count: self.count(kind))
                    : Self.all(of: kind, width: width)
            }
        }
    }

    /// Some of a kind among the others.
    private static func row(of kind: FoundKind, width: CGFloat, count: Int)
        -> NSCollectionLayoutSection
    {
        switch kind {
        case .songs:
            let rows = min(3, max(count, 1))
            // The next column looks in from the edge.
            return HomeController.row(
                width: width - 2 * Look.margin - (count > 3 ? 20 : 0), height: SongCell.height,
                rows: rows, gap: 0, between: 12)
        case .artists:
            return HomeController.row(width: PersonCell.side, height: PersonCell.side + 32)
        case .albums, .playlists:
            return HomeController.row(width: CoverCell.side, height: CoverCell.side + 62)
        case .lyrics: return lines(height: WordsCell.height, side: Look.margin, named: true)
        }
    }

    /// All of a kind, one after another.
    private static func all(of kind: FoundKind, width: CGFloat) -> NSCollectionLayoutSection {
        switch kind {
        case .songs: lines(height: SongCell.height, side: Look.margin)
        case .lyrics: lines(height: WordsCell.height, side: Look.margin)
        case .artists: grid(width: width, side: PersonCell.side - 10, under: 32)
        case .albums, .playlists: grid(width: width, side: CoverCell.side - 10, under: 62)
        }
    }

    private static func lines(height: CGFloat, side: CGFloat, named: Bool = false)
        -> NSCollectionLayoutSection
    {
        let size = NSCollectionLayoutSize(
            widthDimension: .fractionalWidth(1), heightDimension: .absolute(height))
        let group = NSCollectionLayoutGroup.horizontal(
            layoutSize: size, subitems: [NSCollectionLayoutItem(layoutSize: size)])
        let section = NSCollectionLayoutSection(group: group)
        section.contentInsets = .init(top: 0, leading: side, bottom: 0, trailing: side)
        if named {
            let header = SectionHeader.item()
            // The rows reach the edges, their name does not.
            if side == 0 {
                header.contentInsets = .init(
                    top: 0, leading: Look.margin, bottom: 0, trailing: Look.margin)
            }
            section.boundarySupplementaryItems = [header]
        }
        return section
    }

    /// `side`: the least width of a card.
    static func grid(width: CGFloat, side least: CGFloat, under: CGFloat)
        -> NSCollectionLayoutSection
    {
        let gap: CGFloat = 12
        let room = width - 2 * Look.margin
        let count = max(2, Int((room + gap) / (least + gap)))
        let side = (room - gap * CGFloat(count - 1)) / CGFloat(count)
        let group = NSCollectionLayoutGroup.horizontal(
            layoutSize: .init(
                widthDimension: .fractionalWidth(1), heightDimension: .absolute(side + under)),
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
    }

    // MARK: Playing and opening

    @objc private func showPlayback() {
        for cell in list.visibleCells { (cell as? PlaybackCell)?.showPlayback() }
    }

    func collectionView(
        _ list: UICollectionView, willDisplay cell: UICollectionViewCell, forItemAt place: IndexPath
    ) {
        (cell as? PlaybackCell)?.showPlayback()
        guard let kind, showsResults else { return }
        if cell is TailCell || place.section == 1 && place.item >= count(kind) - 8 { loadMore() }
    }

    func collectionView(
        _ list: UICollectionView, shouldHighlightItemAt place: IndexPath
    ) -> Bool {
        switch items.itemIdentifier(for: place) {
        case .chips, .tail, nil: false
        case .song(let song): !song.unavailable
        case .words(let found): !found.song.unavailable
        default: true
        }
    }

    func collectionView(_ list: UICollectionView, didSelectItemAt place: IndexPath) {
        list.deselectItem(at: place, animated: true)
        switch items.itemIdentifier(for: place) {
        case .query(_, let text): look(for: text)
        case .song(let song):
            guard let found else { return }
            play(song, of: found.songsPage, at: found.songs.firstIndex { $0.id == song.id })
        case .words(let one):
            guard let found else { return }
            play(
                one.song, of: found.wordsPage,
                at: found.words.firstIndex { $0.song.id == one.song.id })
        case .card(let kind, let card):
            let page = screen(for: card)
            if kind != .artists {
                page.preferredTransition = .zoom { [weak self] _ in
                    (self?.list.cellForItem(at: place) as? CoverCell)?.cover
                }
            }
            navigationController?.pushViewController(page, animated: true)
        case .chips, .tail, nil: break
        }
    }

    private func play(_ song: Song, of page: String, at index: Int?) {
        guard !song.unavailable, let index else { return }
        let now = Store.shared.now
        if now.song?.id == song.id, now.from == page {
            Store.shared.toggle()
            return
        }
        SystemControls.shared.activate()
        Store.shared.core.playFrom(id: page, index: UInt32(index))
    }
}

/// What kind of results to show.
private final class ChipsCell: UICollectionViewCell {
    var choose: ((FoundKind?) -> Void)?

    private let chips: [(kind: FoundKind?, title: String, button: UIButton)] = [
        (nil, say("Всё", "All")), (.songs, say("Треки", "Tracks")),
        (.artists, say("Исполнители", "Artists")), (.albums, say("Альбомы", "Albums")),
        (.playlists, say("Плейлисты", "Playlists")), (.lyrics, say("В тексте", "In lyrics")),
    ].map { ($0.0, $0.1, UIButton(configuration: .glass())) }

    override init(frame: CGRect) {
        super.init(frame: frame)
        let row = UIStackView(arrangedSubviews: chips.map(\.button))
        row.spacing = 8
        for chip in chips {
            chip.button.addAction(
                UIAction { [weak self] _ in self?.choose?(chip.kind) },
                for: .primaryActionTriggered)
        }
        let strip = Strip()
        strip.showsHorizontalScrollIndicator = false
        strip.contentInsetAdjustmentBehavior = .never
        strip.clipsToBounds = false
        strip.add(row)
        contentView.add(strip)
        NSLayoutConstraint.activate([
            strip.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            strip.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            strip.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            strip.heightAnchor.constraint(equalToConstant: 36),
            row.topAnchor.constraint(equalTo: strip.contentLayoutGuide.topAnchor),
            row.bottomAnchor.constraint(equalTo: strip.contentLayoutGuide.bottomAnchor),
            row.leadingAnchor.constraint(
                equalTo: strip.contentLayoutGuide.leadingAnchor, constant: Look.margin),
            row.trailingAnchor.constraint(
                equalTo: strip.contentLayoutGuide.trailingAnchor, constant: -Look.margin),
            row.heightAnchor.constraint(equalTo: strip.frameLayoutGuide.heightAnchor),
        ])
        show(nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ chosen: FoundKind?) {
        for chip in chips { chip.button.show(chip: chip.title, on: chip.kind == chosen) }
    }
}

/// A search to begin with a tap.
private final class QueryCell: UICollectionViewCell {
    static let height: CGFloat = 46

    private let sign = UIImageView()
    private let name = UILabel()
    private let cross = UIButton(configuration: .plain())
    private var remove: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        sign.tintColor = .secondaryLabel
        sign.preferredSymbolConfiguration = .init(pointSize: 15)
        sign.contentMode = .center
        name.font = .rounded(16.5, .regular, style: .body)
        cross.configuration?.image = UIImage(systemName: "xmark")
        cross.configuration?.baseForegroundColor = .tertiaryLabel
        cross.configuration?.preferredSymbolConfigurationForImage = .init(
            pointSize: 12, weight: .semibold)
        cross.configuration?.contentInsets = .zero
        cross.accessibilityLabel = say("Убрать из недавних", "Remove from recent")
        cross.addAction(
            UIAction { [weak self] _ in self?.remove?() }, for: .primaryActionTriggered)
        contentView.add(sign, name, cross)
        NSLayoutConstraint.activate([
            sign.leadingAnchor.constraint(
                equalTo: contentView.leadingAnchor, constant: Look.margin),
            sign.widthAnchor.constraint(equalToConstant: 24),
            sign.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            name.leadingAnchor.constraint(equalTo: sign.trailingAnchor, constant: 12),
            name.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            name.trailingAnchor.constraint(lessThanOrEqualTo: cross.leadingAnchor),
            cross.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -4),
            cross.widthAnchor.constraint(equalToConstant: 44),
            cross.heightAnchor.constraint(equalToConstant: 44),
            cross.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { name.alpha = isHighlighted ? 0.5 : 1 }
    }

    func show(_ text: String, symbol: String, remove: (() -> Void)?) {
        name.text = text
        sign.image = UIImage(systemName: symbol)
        self.remove = remove
        cross.isHidden = remove == nil
    }
}

/// A song found by its words, with the words.
private final class WordsCell: UICollectionViewCell, PlaybackCell {
    static let height = SongCell.height + 42

    private let face = SongFace(margin: 0)
    private let words = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        words.font = .rounded(13.5, .regular, style: .footnote)
        words.textColor = .secondaryLabel
        words.numberOfLines = 2
        contentView.add(face, words)
        NSLayoutConstraint.activate([
            face.topAnchor.constraint(equalTo: contentView.topAnchor),
            face.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            face.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            face.heightAnchor.constraint(equalToConstant: SongCell.height),
            words.topAnchor.constraint(equalTo: face.bottomAnchor),
            words.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 62),
            words.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { contentView.alpha = isHighlighted ? 0.5 : 1 }
    }

    func show(_ found: FoundWords, more: @escaping () -> Void) {
        face.show(found.song, more: more)
        words.text = found.text
    }

    func showPlayback() { face.showPlayback() }
}
