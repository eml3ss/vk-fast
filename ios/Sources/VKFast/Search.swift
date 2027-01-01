// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// The search of its own tab: what was looked for lately and what others look
/// for, suggestions while typing, and what is found, on pages side by side.
final class SearchController: UIViewController, UIScrollViewDelegate, UISearchResultsUpdating,
    UISearchBarDelegate
{
    /// The pages: some of each kind, then all of one.
    fileprivate static let kinds: [FoundKind?] = [
        nil, .songs, .artists, .albums, .playlists, .lyrics,
    ]

    /// It is on the screen.
    var appeared: (() -> Void)?

    private let search = UISearchController(searchResultsController: nil)
    /// What to search for.
    private lazy var asked = SearchList(.queries, of: self)
    private lazy var pages = Self.kinds.map { SearchList(.found($0), of: self) }
    /// Turned by a finger that came down on a button too.
    private let pager = Strip()
    private let chips = ChipsBar()
    private var current = 0
    private var moving: UIViewPropertyAnimator?

    fileprivate private(set) var popular: [String] = []
    fileprivate private(set) var hints: [String] = []
    private var hinting: Task<Void, Never>?
    /// What the results are for; they show while it stands in the field.
    private var query: String?
    fileprivate private(set) var found: Found?
    fileprivate private(set) var loading = false
    fileprivate private(set) var problem: String?
    private var loadingMore = false

    fileprivate var text: String {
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
        clearBar()
        // Before iOS 26 the field is under the title, and stays there.
        navigationItem.hidesSearchBarWhenScrolling = false
        definesPresentationContext = true
        pager.isPagingEnabled = true
        pager.showsHorizontalScrollIndicator = false
        pager.showsVerticalScrollIndicator = false
        pager.contentInsetAdjustmentBehavior = .never
        pager.scrollsToTop = false
        pager.keyboardDismissMode = .onDrag
        pager.hideTopEdge()
        pager.delegate = self
        pages.forEach(pager.addSubview)
        chips.choose = { [weak self] in self?.choose($0) }
        view.add(asked, pager, chips)
        for under in [asked, pager] { under.fill(view) }
        NSLayoutConstraint.activate([
            chips.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            chips.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            chips.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            chips.heightAnchor.constraint(equalToConstant: ChipsBar.height),
        ])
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

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        // The tab bar is done with the opening by then.
        DispatchQueue.main.async { [weak self] in self?.appeared?() }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let size = pager.bounds.size
        if pages[0].bounds.size != size || pager.contentSize.width != size.width * CGFloat(pages.count) {
            stop()
            layPages()
        }
        // The page is faintly blurred under the pills too.
        let clock = view.window?.safeAreaInsets.top ?? 0
        let room = max(0, view.safeAreaInsets.top - clock) + ChipsBar.height
        for page in pages {
            page.veil?.room = room
            page.safe = view.safeAreaInsets
        }
    }

    /// The last rows come out from under the keyboard.
    @objc private func keyboardMoves(_ note: Notification) {
        guard let window = view.window,
            let place = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
        else { return }
        let keyboard = window.convert(place, from: window.screen.coordinateSpace)
        let hidden = max(0, view.bounds.maxY - view.convert(keyboard, from: window).minY)
        let inset = hidden > 0 ? max(0, hidden - view.safeAreaInsets.bottom) + 64 : 0
        for list in [asked] + pages { list.under = inset }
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

    /// `remember`: the listener asked for it in so many words.
    func look(for new: String, remember: Bool = true) {
        hinting?.cancel()
        // First: setting the field asks for what to show.
        query = new
        search.searchBar.text = new
        search.searchBar.resignFirstResponder()
        if remember { Store.shared.rememberSearch(new) }
        found = Store.shared.core.found(query: new)
        stop()
        turn(to: 0)
        layPages()
        load()
        for page in pages { page.toTop() }
    }

    fileprivate func load() {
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

    /// The next ones of the kind whose page is open, once its end is near.
    fileprivate func loadMore() {
        guard let query, showsResults, let kind = Self.kinds[current], !loading, !loadingMore,
            found?.more.contains(kind) == true
        else { return }
        loadingMore = true
        Task { [weak self] in
            let new = try? await Store.shared.core.searchMore(query: query, kind: kind)
            guard let self else { return }
            self.loadingMore = false
            if let new, self.query == query {
                self.found = new
                self.fill()
            } else if Self.kinds[self.current] != kind {
                // Another page has been waiting for its turn.
                self.pages[self.current].reach()
            }
        }
    }

    fileprivate func opens(_ kind: FoundKind) -> Bool {
        showsResults && Self.kinds[current] == kind
    }

    // MARK: What is shown

    fileprivate func count(_ kind: FoundKind) -> Int {
        guard let found else { return 0 }
        return switch kind {
        case .songs: found.songs.count
        case .artists: found.artists.count
        case .albums: found.albums.count
        case .playlists: found.playlists.count
        case .lyrics: found.words.count
        }
    }

    fileprivate func fill() {
        guard isViewLoaded else { return }
        let results = showsResults
        asked.isHidden = results
        pager.isHidden = !results
        chips.isHidden = !results
        follow(results ? pages[current] : asked)
        guard results else { return asked.fill() }
        for page in pages { page.stale = true }
        prepare()
        pages[current].reach()
    }

    /// The open page and those beside it, which a finger may bring in.
    private func prepare() {
        for (index, page) in pages.enumerated() where page.stale && abs(index - current) < 2 {
            page.fill()
        }
    }

    /// The bars go by the list that is open.
    private func follow(_ open: SearchList) {
        for list in [asked] + pages {
            list.list.scrollsToTop = list === open
            list.accessibilityElementsHidden = list !== open
        }
        if contentScrollView(for: .top) !== open.list { setContentScrollView(open.list) }
    }

    @objc private func showPlayback() {
        for list in [asked] + pages { list.showPlayback() }
    }

    // MARK: Pages

    private func layPages() {
        let size = pager.bounds.size
        for (index, page) in pages.enumerated() {
            page.frame = CGRect(
                origin: CGPoint(x: CGFloat(index) * size.width, y: 0), size: size)
            page.isHidden = false
        }
        pager.contentSize = CGSize(width: size.width * CGFloat(pages.count), height: size.height)
        pager.setContentOffset(CGPoint(x: CGFloat(current) * size.width, y: 0), animated: false)
    }

    private func turn(to index: Int) {
        current = index
        chips.show(Self.kinds[index])
        if showsResults { follow(pages[index]) }
    }

    /// Takes the pages where they are seen now.
    private func stop() {
        guard let moving else { return }
        self.moving = nil
        moving.stopAnimation(true)
    }

    /// Slides the page in from its side, as a finger would: a far one comes
    /// straight after the open one, without those between them.
    fileprivate func choose(_ kind: FoundKind?) {
        guard let index = Self.kinds.firstIndex(of: kind), index != current else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        stop()
        let (old, width) = (current, pager.bounds.width)
        let aside = pager.contentOffset.x - CGFloat(old) * width
        turn(to: index)
        if pages[index].stale { pages[index].fill() }
        pages[index].layoutIfNeeded()
        let start = CGFloat(index > old ? index - 1 : index + 1) * width
        for (place, page) in pages.enumerated() {
            page.frame.origin.x = CGFloat(place) * width
            page.isHidden = place != old && place != index
        }
        pages[old].frame.origin.x = start
        let animator = UIViewPropertyAnimator(duration: 0.38, dampingRatio: 1) {
            self.pager.contentOffset.x = CGFloat(index) * width
        }
        // Known before the pages jump: it is not a finger that moves them.
        moving = animator
        pager.setContentOffset(CGPoint(x: start + aside, y: 0), animated: false)
        animator.addCompletion { [weak self] _ in
            guard let self else { return }
            self.moving = nil
            self.layPages()
            self.settled()
        }
        FullRate.shared.hold(for: 0.6)
        animator.startAnimation()
    }

    private func settled() {
        prepare()
        pages[current].reach()
    }

    func scrollViewWillBeginDragging(_ pager: UIScrollView) {
        if moving != nil {
            stop()
            let seen = pager.contentOffset
            layPages()
            pager.contentOffset = seen
        }
        prepare()
    }

    func scrollViewDidScroll(_ pager: UIScrollView) {
        guard moving == nil, pager.isDragging || pager.isDecelerating, pager.bounds.width > 0
        else { return }
        FullRate.shared.hold(for: 0.3)
        let index = Int((pager.contentOffset.x / pager.bounds.width).rounded())
        guard pages.indices.contains(index), index != current else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        turn(to: index)
    }

    func scrollViewDidEndDragging(_ pager: UIScrollView, willDecelerate: Bool) {
        if !willDecelerate { settled() }
    }

    func scrollViewDidEndDecelerating(_ pager: UIScrollView) { settled() }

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
}

/// One list of the search: what to look for, or what is found.
private final class SearchList: UIView, UICollectionViewDelegate {
    enum Kind: Equatable {
        case queries
        /// All of a kind; none: some of each.
        case found(FoundKind?)
    }

    private enum Section: Hashable {
        case history, popular, hints, tail
        case found(FoundKind)
    }

    private enum Item: Hashable {
        case tail
        case query(Section, String)
        case song(Song)
        case card(FoundKind, Card)
        case words(FoundWords)
    }

    /// Of each kind where all of them stand together.
    private static let few = 12

    /// What is found has changed since it was filled.
    var stale = true
    /// What the keyboard covers.
    var under: CGFloat = 0 { didSet { setInsets() } }
    /// What the bars cover. Told by the screen: a page beside it is not on the
    /// screen for the system to reckon it.
    var safe = UIEdgeInsets.zero { didSet { if safe != oldValue { setInsets() } } }
    private(set) lazy var list = UICollectionView(
        frame: .zero, collectionViewLayout: layout())
    private(set) var veil: TopVeil?

    private unowned let owner: SearchController
    private let shows: Kind
    private lazy var items = source()
    /// At its start until a finger moves it, whatever the bars do.
    private var moved = false

    /// The only kind here.
    private var kind: FoundKind? {
        if case .found(let kind) = shows { kind } else { nil }
    }

    init(_ shows: Kind, of owner: SearchController) {
        self.shows = shows
        self.owner = owner
        super.init(frame: .zero)
        list.backgroundColor = .clear
        list.delegate = self
        list.alwaysBounceVertical = true
        list.keyboardDismissMode = .onDrag
        if shows != .queries {
            list.contentInsetAdjustmentBehavior = .never
            list.automaticallyAdjustsScrollIndicatorInsets = false
        }
        add(list)
        list.fill(self)
        veil = TopVeil(over: list)
        // No title stands there while the field is open.
        veil?.room = 14
    }

    required init?(coder: NSCoder) { fatalError() }

    private func setInsets() {
        // The pills lie over the start of what is found.
        let top = shows == .queries ? 0 : safe.top + ChipsBar.height
        let insets = UIEdgeInsets(top: top, left: 0, bottom: safe.bottom + under, right: 0)
        list.contentInset = insets
        list.verticalScrollIndicatorInsets = insets
    }

    func toTop() {
        moved = false
        list.setContentOffset(
            CGPoint(x: 0, y: -list.adjustedContentInset.top), animated: false)
    }

    func scrollViewDidChangeAdjustedContentInset(_ list: UIScrollView) {
        if !moved { toTop() }
    }

    func scrollViewWillBeginDragging(_ list: UIScrollView) { moved = true }

    // MARK: What is shown

    private func entries(_ kind: FoundKind) -> [Item] {
        guard let found = owner.found else { return [] }
        return switch kind {
        case .songs: found.songs.map { .song($0) }
        case .artists: found.artists.map { .card(kind, $0) }
        case .albums: found.albums.map { .card(kind, $0) }
        case .playlists: found.playlists.map { .card(kind, $0) }
        case .lyrics: found.words.map { .words($0) }
        }
    }

    func fill() {
        stale = false
        var shown = NSDiffableDataSourceSnapshot<Section, Item>()
        func add(_ section: Section, _ new: [Item]) {
            guard !new.isEmpty else { return }
            shown.appendSections([section])
            var seen = Set<Item>()
            shown.appendItems(new.filter { seen.insert($0).inserted })
        }
        switch shows {
        case .queries where owner.text.isEmpty:
            add(.history, Store.shared.searches.map { .query(.history, $0) })
            add(.popular, owner.popular.prefix(10).map { .query(.popular, $0) })
        case .queries: add(.hints, owner.hints.map { .query(.hints, $0) })
        case .found(let kind?):
            add(.found(kind), entries(kind))
            if owner.loading || owner.problem != nil || owner.count(kind) == 0 || goesOn {
                add(.tail, [.tail])
            }
        case .found(nil):
            let kinds = SearchController.kinds.compactMap { $0 }
            for kind in kinds {
                let most = kind == .lyrics ? 3 : Self.few
                add(.found(kind), Array(entries(kind).prefix(most)))
            }
            let empty = kinds.allSatisfy { owner.count($0) == 0 }
            if owner.loading || owner.problem != nil || empty { add(.tail, [.tail]) }
        }
        items.apply(shown, animatingDifferences: false)
        for cell in list.visibleCells {
            if let cell = cell as? TailCell { show(tail: cell) }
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
    }

    /// VK has more of its kind.
    private var goesOn: Bool {
        kind.map { owner.found?.more.contains($0) == true } ?? false
    }

    /// Asks for more when its end can be seen already.
    func reach() {
        guard let kind, goesOn else { return }
        list.layoutIfNeeded()
        let near = owner.count(kind) - 8
        if near <= 0 || list.indexPathsForVisibleItems.contains(where: { $0.item >= near }) {
            owner.loadMore()
        }
    }

    func showPlayback() {
        for cell in list.visibleCells { (cell as? PlaybackCell)?.showPlayback() }
    }

    private func show(tail: TailCell) {
        let waits = owner.loading || goesOn
        if let problem = owner.problem {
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
                        self?.owner.fill()
                    }
                ))
        case .popular: header.show(say("Популярные запросы", "Popular searches"))
        case .found(let kind):
            let shown = items.snapshot().numberOfItems(inSection: section)
            let more = owner.count(kind) > shown || owner.found?.more.contains(kind) == true
            header.show(
                name(of: kind), open: more ? { [weak self] in self?.owner.choose(kind) } : nil)
        case .hints, .tail: header.show("")
        }
    }

    private func source() -> UICollectionViewDiffableDataSource<Section, Item> {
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
                        self?.owner.fill()
                    })
        }
        let song = UICollectionView.CellRegistration<SongTile, Song> { [weak self] cell, _, song in
            cell.face.show(song) { [weak self] in
                guard let self, let page = self.owner.found?.songsPage else { return }
                Store.shared.showActions(.page(id: page, song: song.id), over: self.owner)
            }
        }
        let words = UICollectionView.CellRegistration<SongTile, FoundWords> {
            [weak self] cell, _, found in
            cell.face.show(found.song, quote: found.text) { [weak self] in
                guard let self, let page = self.owner.found?.wordsPage else { return }
                Store.shared.showActions(.page(id: page, song: found.song.id), over: self.owner)
            }
        }
        let cover = UICollectionView.CellRegistration<CoverCell, Card> { [weak self] cell, _, card in
            cell.show(card) { Store.shared.play(.page(card.id), over: self?.owner) }
        }
        let person = UICollectionView.CellRegistration<PersonCell, Card> { cell, _, card in
            cell.show(card)
        }
        let tail = UICollectionView.CellRegistration<TailCell, Void> { [weak self] cell, _, _ in
            cell.again = { [weak self] in self?.owner.load() }
            self?.show(tail: cell)
        }
        let source = UICollectionViewDiffableDataSource<Section, Item>(collectionView: list) {
            list, place, item in
            switch item {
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
            case .tail: return Self.lines(height: 150, side: 0)
            case .hints: return Self.lines(height: QueryCell.height, side: 0)
            case .history, .popular:
                return Self.lines(height: QueryCell.height, side: 0, named: true)
            case .found(let kind):
                return self.kind == nil
                    ? Self.row(of: kind, width: width, count: self.owner.count(kind))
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
        case .lyrics: return lines(height: SongCell.height, side: Look.margin, named: true)
        }
    }

    /// All of a kind, one after another.
    private static func all(of kind: FoundKind, width: CGFloat) -> NSCollectionLayoutSection {
        switch kind {
        case .songs, .lyrics: lines(height: SongCell.height, side: Look.margin)
        case .artists: SearchController.grid(width: width, side: PersonCell.side - 10, under: 32)
        case .albums, .playlists:
            SearchController.grid(width: width, side: CoverCell.side - 10, under: 62)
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

    // MARK: Playing and opening

    func collectionView(
        _ list: UICollectionView, willDisplay cell: UICollectionViewCell, forItemAt place: IndexPath
    ) {
        (cell as? PlaybackCell)?.showPlayback()
        // Only the open page asks for more: those beside it are laid out too.
        guard let kind, owner.opens(kind) else { return }
        if cell is TailCell || place.item >= owner.count(kind) - 8 { owner.loadMore() }
    }

    func collectionView(
        _ list: UICollectionView, shouldHighlightItemAt place: IndexPath
    ) -> Bool {
        switch items.itemIdentifier(for: place) {
        case .tail, nil: false
        case .song(let song): !song.unavailable
        case .words(let found): !found.song.unavailable
        default: true
        }
    }

    func collectionView(_ list: UICollectionView, didSelectItemAt place: IndexPath) {
        list.deselectItem(at: place, animated: true)
        switch items.itemIdentifier(for: place) {
        case .query(_, let text): owner.look(for: text)
        case .song(let song):
            guard let found = owner.found else { return }
            play(song, of: found.songsPage, at: found.songs.firstIndex { $0.id == song.id })
        case .words(let one):
            guard let found = owner.found else { return }
            play(
                one.song, of: found.wordsPage,
                at: found.words.firstIndex { $0.song.id == one.song.id })
        case .card(let kind, let card):
            let page = screen(for: card)
            if kind != .artists {
                page.grow { [weak self] in
                    (self?.list.cellForItem(at: place) as? CoverCell)?.cover
                }
            }
            owner.navigationController?.pushViewController(page, animated: true)
        case .tail, nil: break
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

/// What kind of results to show: pills over the pages.
private final class ChipsBar: UIView {
    static let height: CGFloat = 52

    var choose: ((FoundKind?) -> Void)?

    private let strip = Strip()
    private let chips: [(kind: FoundKind?, title: String, button: Pill)] = [
        (nil, say("Всё", "All")), (.songs, say("Треки", "Tracks")),
        (.artists, say("Исполнители", "Artists")), (.albums, say("Альбомы", "Albums")),
        (.playlists, say("Плейлисты", "Playlists")), (.lyrics, say("В тексте", "In lyrics")),
    ].map { ($0.0, $0.1, Pill(clear: false)) }
    private var chosen: FoundKind?

    init() {
        super.init(frame: .zero)
        let row = UIStackView(arrangedSubviews: chips.map(\.button))
        row.spacing = 8
        for chip in chips {
            chip.button.show(chip: chip.title, on: chip.kind == chosen)
            chip.button.addAction(
                UIAction { [weak self] _ in self?.choose?(chip.kind) },
                for: .primaryActionTriggered)
        }
        strip.showsHorizontalScrollIndicator = false
        strip.contentInsetAdjustmentBehavior = .never
        strip.scrollsToTop = false
        strip.clipsToBounds = false
        strip.add(row)
        add(strip)
        NSLayoutConstraint.activate([
            strip.leadingAnchor.constraint(equalTo: leadingAnchor),
            strip.trailingAnchor.constraint(equalTo: trailingAnchor),
            strip.centerYAnchor.constraint(equalTo: centerYAnchor),
            strip.heightAnchor.constraint(equalToConstant: Pill.height),
            row.topAnchor.constraint(equalTo: strip.contentLayoutGuide.topAnchor),
            row.bottomAnchor.constraint(equalTo: strip.contentLayoutGuide.bottomAnchor),
            row.leadingAnchor.constraint(
                equalTo: strip.contentLayoutGuide.leadingAnchor, constant: Look.margin),
            row.trailingAnchor.constraint(
                equalTo: strip.contentLayoutGuide.trailingAnchor, constant: -Look.margin),
            row.heightAnchor.constraint(equalTo: strip.frameLayoutGuide.heightAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// Lights its pill and brings it to the middle, as far as the row goes.
    func show(_ new: FoundKind?) {
        guard new != chosen else { return }
        for chip in chips where chip.kind == chosen || chip.kind == new {
            chip.button.show(chip: chip.title, on: chip.kind == new)
        }
        chosen = new
        guard let button = chips.first(where: { $0.kind == new })?.button else { return }
        let middle = strip.convert(button.bounds, from: button).midX
        let most = max(0, strip.contentSize.width - strip.bounds.width)
        let x = (middle - strip.bounds.width / 2).clamped(0...most)
        strip.setContentOffset(CGPoint(x: x, y: 0), animated: window != nil)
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
