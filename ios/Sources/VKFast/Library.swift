// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// The listener's own music: tiles that lead to what else there is, and the
/// songs under them.
final class LibraryController: UITableViewController, UISearchResultsUpdating {
    private enum Order: Int, CaseIterable {
        case newest, oldest, title, artist, length

        var name: String {
            switch self {
            case .newest: say("Сначала новые", "Newest first")
            case .oldest: say("Сначала старые", "Oldest first")
            case .title: say("По названию", "By title")
            case .artist: say("По исполнителю", "By artist")
            case .length: say("По длительности", "By length")
            }
        }
    }

    static let id = "library"
    private static let orderKey = "library-order"

    private let header = LibraryHeader()
    private var flying: FlyingTitle?
    private var veil: TopVeil?
    private let search = UISearchController(searchResultsController: nil)
    private lazy var state = StateView { [weak self] in self?.load() }
    private var songs: [Song] = []
    private var more = false
    private var loaded = false
    private var problem: String?
    /// The songs of the chip, ordered, and those of them that are searched
    /// for: their places among `songs`.
    private var listed: [Int] = []
    private var rows: [Int] = []
    private var onlyOffline = false
    /// What plays without the network, once it is looked up.
    private var offline: Set<String>?
    private var order =
        Order(rawValue: UserDefaults.standard.integer(forKey: orderKey)) ?? .newest

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Библиотека", "Library")
        // Said by the title on the page.
        navigationItem.titleView = UIView()
        navigationItem.rightBarButtonItem = accountButton()
        veil = TopVeil(over: tableView)
        flying = FlyingTitle(
            say("Библиотека", "Library"), over: tableView,
            beside: navigationItem.rightBarButtonItem?.customView)
        view.backgroundColor = .systemBackground
        tableView.register(SongCell.self, forCellReuseIdentifier: "song")
        tableView.rowHeight = SongCell.height
        tableView.separatorStyle = .none
        tableView.keyboardDismissMode = .onDrag
        refreshControl = UIRefreshControl(
            frame: .zero, primaryAction: UIAction { [weak self] _ in self?.load() })

        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = say("Поиск по трекам", "Search tracks")
        navigationItem.searchController = search
        navigationItem.preferredSearchBarPlacement = .stacked
        definesPresentationContext = true

        header.shuffle.addAction(
            UIAction { [weak self] _ in self?.shuffle() }, for: .primaryActionTriggered)
        header.search.addAction(
            UIAction { [weak self] _ in
                self?.search.isActive = true
                // The field is there only once the search is open.
                DispatchQueue.main.async { self?.search.searchBar.becomeFirstResponder() }
            }, for: .primaryActionTriggered)
        header.choose = { [weak self] in self?.choose(offline: $0) }
        header.open = { [weak self] shelf in
            let page: UIViewController =
                shelf == .recent
                ? PageController(card: Store.shared.shelves?.recent ?? Shelf.recentCard)
                : ShelfController(shelf)
            self?.navigationController?.pushViewController(page, animated: true)
        }
        showOrder()
        tableView.tableHeaderView = header
        let center = NotificationCenter.default
        center.addObserver(
            self, selector: #selector(pageChanged), name: .pageChanged, object: nil)
        center.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        center.addObserver(
            self, selector: #selector(showShelves), name: .shelvesChanged, object: nil)
        showShelves()
        load()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        // What played meanwhile has its cover on a tile.
        if loaded { Store.shared.loadShelves(over: nil) }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        fit(header)
        flying?.lay()
        if let footer = tableView.tableFooterView, footer.frame.width != tableView.bounds.width {
            footer.frame.size.width = tableView.bounds.width
            tableView.tableFooterView = footer
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        flying?.lay()
    }

    // MARK: Loading

    private func load() {
        problem = nil
        fill()
        Store.shared.loadShelves(over: self)
        Task { [weak self] in
            do {
                let page = try await Store.shared.core.openPage(id: Self.id)
                self?.loaded = true
                self?.show(page)
            } catch {
                if case Failure.SignedOut = error {
                    Store.shared.report(error, over: self)
                } else if self?.loaded == true {
                    Store.shared.report(error, over: self)
                } else {
                    self?.problem = error.text
                    self?.fill()
                }
            }
            self?.refreshControl?.endRefreshing()
        }
    }

    private func show(_ page: Page) {
        songs = page.songs
        more = page.more
        fill()
        if onlyOffline { lookOffline() }
    }

    @objc private func pageChanged(_ note: Notification) {
        guard loaded, note.object as? String == Self.id,
            let page = Store.shared.core.page(id: Self.id)
        else { return }
        show(page)
    }

    @objc private func showShelves() { header.show(Store.shared.shelves) }

    private func lookOffline() {
        Task { [weak self] in
            let found = try? await Store.shared.core.offlineSongs()
            guard let self, self.onlyOffline else { return }
            self.offline = Set(found ?? [])
            self.fill()
        }
    }

    // MARK: What is shown

    private func fill() {
        listed = Array(songs.indices)
        if onlyOffline { listed = listed.filter { offline?.contains(songs[$0].id) == true } }
        func sort(by text: KeyPath<Song, String>) {
            listed.sort {
                songs[$0][keyPath: text].localizedStandardCompare(songs[$1][keyPath: text])
                    == .orderedAscending
            }
        }
        switch order {
        case .newest: break
        case .oldest: listed.reverse()
        case .title: sort(by: \.title)
        case .artist: sort(by: \.artist)
        case .length: listed.sort { songs[$0].seconds < songs[$1].seconds }
        }
        let words = (search.searchBar.text ?? "").split(separator: " ")
        rows =
            words.isEmpty
            ? listed
            : listed.filter { index in
                let song = songs[index]
                return words.allSatisfy {
                    song.title.localizedStandardContains($0)
                        || song.artist.localizedStandardContains($0)
                }
            }
        // While it is still loading there is no number to tell.
        header.show(
            count: more && !onlyOffline || !loaded ? nil : listed.count, ready: !listed.isEmpty)
        tableView.reloadData()
        showState(searched: !words.isEmpty)
    }

    private func showState(searched: Bool) {
        var text: String?
        var waits = false
        if let problem {
            state.show(problem)
        } else if !loaded || (onlyOffline && offline == nil) {
            waits = true
        } else if rows.isEmpty, !more {
            text =
                searched
                ? say("Ничего не нашлось", "Nothing found")
                : onlyOffline
                    ? say(
                        "Здесь будут треки, которые уже сохранились в памяти телефона",
                        "Tracks already kept on this phone will be here")
                    : say("Здесь будут твои треки", "Your tracks will be here")
        } else {
            waits = more
        }
        if waits { state.show(nil) }
        if let text { state.tell(text) }
        guard problem != nil || waits || text != nil else {
            tableView.tableFooterView = UIView()
            return
        }
        state.isLayoutMarginsRelativeArrangement = true
        state.layoutMargins = .init(top: 24, left: 32, bottom: 24, right: 32)
        state.frame = CGRect(x: 0, y: 0, width: tableView.bounds.width, height: 150)
        tableView.tableFooterView = state
    }

    func updateSearchResults(for search: UISearchController) {
        // Only the songs are searched: the rest would push them down.
        let wanted: UIView? = search.isActive ? nil : header
        // The field takes the place of the title.
        flying?.isHidden = search.isActive
        if tableView.tableHeaderView !== wanted { tableView.tableHeaderView = wanted }
        fill()
    }

    private func choose(offline only: Bool) {
        guard only != onlyOffline else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        onlyOffline = only
        offline = nil
        header.show(offline: only)
        if only { lookOffline() }
        fill()
    }

    private func showOrder() {
        header.sort.menu = UIMenu(
            options: .singleSelection,
            children: Order.allCases.map { order in
                UIAction(title: order.name, state: order == self.order ? .on : .off) {
                    [weak self] _ in
                    self?.order = order
                    UserDefaults.standard.set(order.rawValue, forKey: Self.orderKey)
                    self?.showOrder()
                    self?.fill()
                }
            })
    }

    // MARK: Playing

    /// All the songs as VK has them: the list goes on as it loads.
    private var whole: Bool { order == .newest && !onlyOffline }

    private func shuffle() {
        buzz(.medium)
        if onlyOffline {
            SystemControls.shared.activate()
            Store.shared.core.playSongs(
                id: Self.id, songs: listed.map { songs[$0].id }, start: nil)
        } else {
            Store.shared.shuffle(page: Self.id, over: self)
        }
    }

    @objc private func showPlayback() {
        for cell in tableView.visibleCells { (cell as? SongCell)?.showPlayback() }
    }

    override func tableView(_ table: UITableView, numberOfRowsInSection: Int) -> Int { rows.count }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell = table.dequeueReusableCell(withIdentifier: "song", for: place) as! SongCell
        let index = rows[place.row]
        let song = songs[index]
        cell.show(song) { [weak self] in
            Store.shared.showActions(.page(id: Self.id, song: song.id), over: self)
        }
        return cell
    }

    override func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        table.deselectRow(at: place, animated: true)
        let index = rows[place.row]
        let song = songs[index]
        guard !song.unavailable else { return }
        let now = Store.shared.now
        if now.song?.id == song.id, now.from.hasPrefix(Self.id) {
            Store.shared.toggle()
            return
        }
        SystemControls.shared.activate()
        if whole {
            Store.shared.core.playFrom(id: Self.id, index: UInt32(index))
        } else {
            // A search only finds the song: the list around it plays on.
            Store.shared.core.playSongs(
                id: Self.id, songs: listed.map { songs[$0].id },
                start: listed.firstIndex(of: index).map(UInt32.init) ?? 0)
        }
    }
}

extension UITableViewController {
    /// A header as tall as what is in it.
    func fit(_ header: UIView) {
        guard tableView.tableHeaderView === header else { return }
        let size = header.systemLayoutSizeFitting(
            CGSize(width: tableView.bounds.width, height: 0),
            withHorizontalFittingPriority: .required, verticalFittingPriority: .fittingSizeLevel)
        if abs(header.frame.height - size.height) > 0.5
            || header.frame.width != tableView.bounds.width
        {
            header.frame = CGRect(
                x: 0, y: 0, width: tableView.bounds.width, height: size.height)
            tableView.tableHeaderView = header
        }
    }
}

/// What the listener's music holds besides its songs.
enum Shelf: CaseIterable {
    case recent, playlists, albums, artists

    /// Until VK has answered.
    static var recentCard: Card {
        Card(id: "recent", title: Shelf.recent.name, subtitle: "", coverUrl: nil)
    }

    var name: String {
        switch self {
        case .recent: say("Недавнее", "Recent")
        case .playlists: say("Плейлисты", "Playlists")
        case .albums: say("Альбомы", "Albums")
        case .artists: say("Артисты", "Artists")
        }
    }

    var color: UIColor {
        switch self {
        case .recent: UIColor(red: 0.44, green: 0.18, blue: 0.46, alpha: 1)
        case .playlists: UIColor(red: 0.2, green: 0.23, blue: 0.5, alpha: 1)
        case .albums: UIColor(red: 0.52, green: 0.27, blue: 0.15, alpha: 1)
        case .artists: UIColor(red: 0.3, green: 0.15, blue: 0.47, alpha: 1)
        }
    }

    var symbol: String {
        switch self {
        case .recent: "clock"
        case .playlists: "music.note.list"
        case .albums: "square.stack"
        case .artists: "music.mic"
        }
    }

    var empty: String {
        switch self {
        case .recent: ""
        case .playlists: say("Плейлистов пока нет", "No playlists yet")
        case .albums: say("Альбомов пока нет", "No albums yet")
        case .artists: say("Подписок на артистов пока нет", "No followed artists yet")
        }
    }

    func cards(_ shelves: Shelves?) -> [Card] {
        switch self {
        case .recent: []
        case .playlists: shelves?.playlists ?? []
        case .albums: shelves?.albums ?? []
        case .artists: shelves?.artists ?? []
        }
    }

    func covers(_ shelves: Shelves?) -> [String] {
        if self == .recent { return shelves?.recentCovers ?? [] }
        var covers: [String] = []
        for cover in cards(shelves).lazy.compactMap(\.coverUrl) where !covers.contains(cover) {
            covers.append(cover)
            if covers.count == 3 { break }
        }
        return covers
    }
}

/// The tiles, the heading of the songs with its buttons, and the chips.
private final class LibraryHeader: UIView {
    let shuffle = UIButton(configuration: .glass())
    let search = UIButton(configuration: .glass())
    let sort = UIButton(configuration: .glass())
    var open: ((Shelf) -> Void)?
    var choose: ((_ offline: Bool) -> Void)?

    private let count = UILabel()
    private let tiles = Shelf.allCases.map(ShelfTile.init)
    private let all = UIButton(configuration: .glass())
    private let offline = UIButton(configuration: .glass())

    init() {
        super.init(frame: .zero)
        let row = Strip()
        row.showsHorizontalScrollIndicator = false
        row.contentInsetAdjustmentBehavior = .never
        let shelf = UIStackView(arrangedSubviews: tiles)
        shelf.spacing = 12
        row.add(shelf)
        for tile in tiles {
            tile.addAction(
                UIAction { [weak self, weak tile] _ in
                    if let tile { self?.open?(tile.shelf) }
                }, for: .touchUpInside)
        }

        let name = UILabel()
        name.text = say("Мои треки", "My tracks")
        name.font = .rounded(22, .bold, style: .title3)
        count.font = .rounded(17, .regular, style: .body)
        count.textColor = .secondaryLabel
        for (button, symbol, label) in [
            (shuffle, "shuffle", say("Перемешать", "Shuffle")),
            (search, "magnifyingglass", say("Поиск по трекам", "Search tracks")),
            (sort, "arrow.up.arrow.down", say("Сортировка", "Sort")),
        ] {
            button.configuration?.image = UIImage(systemName: symbol)
            button.configuration?.preferredSymbolConfigurationForImage = .init(
                pointSize: 15, weight: .semibold)
            button.configuration?.cornerStyle = .capsule
            button.configuration?.contentInsets = .zero
            button.configuration?.baseForegroundColor = .label
            button.accessibilityLabel = label
            button.widthAnchor.constraint(equalToConstant: 40).isActive = true
            button.heightAnchor.constraint(equalToConstant: 40).isActive = true
        }
        sort.showsMenuAsPrimaryAction = true
        let buttons = UIStackView(arrangedSubviews: [shuffle, search, sort])
        buttons.spacing = 8

        all.addAction(UIAction { [weak self] _ in self?.choose?(false) }, for: .touchUpInside)
        offline.addAction(UIAction { [weak self] _ in self?.choose?(true) }, for: .touchUpInside)
        let chips = UIStackView(arrangedSubviews: [all, offline])
        chips.spacing = 8
        show(offline: false)

        add(row, name, count, buttons, chips)
        // The table gives the header no height before it has measured it.
        let foot = chips.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10)
        foot.priority = .init(999)
        let end = buttons.trailingAnchor.constraint(
            equalTo: trailingAnchor, constant: -Look.margin)
        end.priority = .init(999)
        NSLayoutConstraint.activate([
            row.topAnchor.constraint(equalTo: topAnchor, constant: 8),
            row.leadingAnchor.constraint(equalTo: leadingAnchor),
            row.trailingAnchor.constraint(equalTo: trailingAnchor),
            row.heightAnchor.constraint(equalToConstant: ShelfTile.side + ShelfTile.name),
            shelf.topAnchor.constraint(equalTo: row.contentLayoutGuide.topAnchor),
            shelf.bottomAnchor.constraint(equalTo: row.contentLayoutGuide.bottomAnchor),
            shelf.leadingAnchor.constraint(
                equalTo: row.contentLayoutGuide.leadingAnchor, constant: Look.margin),
            shelf.trailingAnchor.constraint(
                equalTo: row.contentLayoutGuide.trailingAnchor, constant: -Look.margin),
            shelf.heightAnchor.constraint(equalTo: row.frameLayoutGuide.heightAnchor),
            buttons.topAnchor.constraint(equalTo: row.bottomAnchor, constant: 22),
            end,
            name.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Look.margin),
            name.centerYAnchor.constraint(equalTo: buttons.centerYAnchor),
            count.leadingAnchor.constraint(equalTo: name.trailingAnchor, constant: 8),
            count.firstBaselineAnchor.constraint(equalTo: name.firstBaselineAnchor),
            count.trailingAnchor.constraint(
                lessThanOrEqualTo: buttons.leadingAnchor, constant: -8),
            chips.topAnchor.constraint(equalTo: buttons.bottomAnchor, constant: 12),
            chips.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            chips.heightAnchor.constraint(equalToConstant: 36),
            foot,
        ])
        show(count: nil, ready: false)
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ shelves: Shelves?) {
        for tile in tiles { tile.show(tile.shelf.covers(shelves)) }
    }

    func show(count number: Int?, ready: Bool) {
        count.text = number.map(String.init)
        shuffle.isEnabled = ready
    }

    func show(offline chosen: Bool) {
        for (chip, title, on) in [
            (all, say("Все", "All"), !chosen),
            (offline, say("Без интернета", "Offline"), chosen),
        ] {
            var look: UIButton.Configuration = on ? .prominentGlass() : .glass()
            look.title = title
            look.cornerStyle = .capsule
            look.contentInsets = .init(top: 0, leading: 15, bottom: 0, trailing: 15)
            look.baseForegroundColor = on ? .white : .label
            look.titleTextAttributesTransformer = .init { old in
                var new = old
                new.font = .rounded(15, .medium, style: .subheadline)
                return new
            }
            chip.configuration = look
            chip.accessibilityTraits = on ? [.button, .selected] : .button
        }
    }
}

/// Scrolls by a finger that came down on a button too.
final class Strip: UIScrollView {
    override func touchesShouldCancel(in view: UIView) -> Bool { true }
}

/// A coloured tile with a few covers fanned out like cards.
private final class ShelfTile: UIControl {
    static let side: CGFloat = 104
    static let name: CGFloat = 28

    /// From the back card to the front one: the middle and the size in parts
    /// of the tile, and the turn in degrees.
    private static let fan: [(x: CGFloat, y: CGFloat, size: CGFloat, turn: CGFloat)] = [
        (0.02, 0.9, 0.56, -16), (0.42, 0.8, 0.58, -8), (0.86, 0.78, 0.64, 26),
    ]

    let shelf: Shelf
    private let cards = fan.map { Picture(side: $0.size * side, radius: 8) }
    private let sign = UIImageView()

    init(_ shelf: Shelf) {
        self.shelf = shelf
        super.init(frame: .zero)
        let face = UIView()
        face.backgroundColor = shelf.color
        face.clipsToBounds = true
        face.layer.cornerRadius = 18
        face.layer.cornerCurve = .continuous
        face.isUserInteractionEnabled = false
        for (card, place) in zip(cards, Self.fan) {
            let side = place.size * Self.side
            card.bounds = CGRect(x: 0, y: 0, width: side, height: side)
            card.center = CGPoint(x: place.x * Self.side, y: place.y * Self.side)
            card.transform = .init(rotationAngle: place.turn * .pi / 180)
            // Turned edges are jagged without it.
            card.layer.allowsEdgeAntialiasing = true
            face.addSubview(card)
        }
        sign.image = UIImage(systemName: shelf.symbol)
        sign.preferredSymbolConfiguration = .init(pointSize: 30, weight: .medium)
        sign.tintColor = .white.withAlphaComponent(0.85)
        sign.contentMode = .center
        let label = UILabel()
        label.text = shelf.name
        label.font = .rounded(13.5, .medium, style: .footnote)
        label.textAlignment = .center
        add(face, label)
        face.add(sign)
        sign.fill(face)
        NSLayoutConstraint.activate([
            widthAnchor.constraint(equalToConstant: Self.side),
            face.topAnchor.constraint(equalTo: topAnchor),
            face.leadingAnchor.constraint(equalTo: leadingAnchor),
            face.trailingAnchor.constraint(equalTo: trailingAnchor),
            face.heightAnchor.constraint(equalToConstant: Self.side),
            label.topAnchor.constraint(equalTo: face.bottomAnchor, constant: 7),
            label.leadingAnchor.constraint(equalTo: leadingAnchor),
            label.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
        isAccessibilityElement = true
        accessibilityLabel = shelf.name
        accessibilityTraits = .button
        show([])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet {
            UIView.animate(withDuration: 0.18, delay: 0, options: .allowUserInteraction) {
                self.transform = self.isHighlighted ? .init(scaleX: 0.95, y: 0.95) : .identity
            }
        }
    }

    /// The first cover is the front one.
    func show(_ covers: [String]) {
        sign.isHidden = !covers.isEmpty
        for (place, card) in cards.reversed().enumerated() {
            card.isHidden = place >= covers.count
            card.show(place < covers.count ? covers[place] : nil)
        }
    }
}

/// The listener's playlists, albums or artists.
final class ShelfController: UITableViewController, UISearchResultsUpdating {
    private let shelf: Shelf
    private let search = UISearchController(searchResultsController: nil)
    private lazy var state = StateView { [weak self] in self?.load() }
    private var cards: [Card] = []
    private var veil: TopVeil?

    init(_ shelf: Shelf) {
        self.shelf = shelf
        super.init(style: .plain)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = shelf.name
        veil = TopVeil(over: tableView)
        view.backgroundColor = .systemBackground
        tableView.register(CardCell.self, forCellReuseIdentifier: "card")
        tableView.rowHeight = CardCell.height
        tableView.separatorStyle = .none
        tableView.keyboardDismissMode = .onDrag
        refreshControl = UIRefreshControl(
            frame: .zero, primaryAction: UIAction { [weak self] _ in self?.load() })
        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        navigationItem.searchController = search
        navigationItem.preferredSearchBarPlacement = .stacked
        definesPresentationContext = true
        let center = NotificationCenter.default
        center.addObserver(
            self, selector: #selector(shelvesChanged), name: .shelvesChanged, object: nil)
        center.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        fill()
        if Store.shared.shelves == nil { load() }
    }

    private func load() {
        Store.shared.loadShelves(over: self)
        fill()
    }

    @objc private func shelvesChanged() {
        refreshControl?.endRefreshing()
        fill()
    }

    func updateSearchResults(for search: UISearchController) { fill() }

    private func fill() {
        let all = shelf.cards(Store.shared.shelves)
        let text = (search.searchBar.text ?? "").trimmingCharacters(in: .whitespaces)
        cards =
            text.isEmpty
            ? all
            : all.filter {
                $0.title.localizedStandardContains(text)
                    || $0.subtitle.localizedStandardContains(text)
            }
        tableView.reloadData()
        guard cards.isEmpty else {
            tableView.tableFooterView = UIView()
            return
        }
        if Store.shared.shelves == nil {
            state.show(Store.shared.shelvesProblem)
        } else {
            state.tell(text.isEmpty ? shelf.empty : say("Ничего не нашлось", "Nothing found"))
        }
        state.isLayoutMarginsRelativeArrangement = true
        state.layoutMargins = .init(top: 24, left: 32, bottom: 24, right: 32)
        state.frame = CGRect(x: 0, y: 0, width: tableView.bounds.width, height: 150)
        tableView.tableFooterView = state
    }

    @objc private func showPlayback() {
        for cell in tableView.visibleCells { (cell as? CardCell)?.showPlayback() }
    }

    override func tableView(_ table: UITableView, numberOfRowsInSection: Int) -> Int { cards.count }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell = table.dequeueReusableCell(withIdentifier: "card", for: place) as! CardCell
        cell.show(cards[place.row], round: shelf == .artists)
        return cell
    }

    override func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        table.deselectRow(at: place, animated: true)
        navigationController?.pushViewController(
            screen(for: cards[place.row]), animated: true)
    }
}

/// A playlist, an album or an artist in a list.
private final class CardCell: UITableViewCell {
    static let height: CGFloat = 68

    private let cover = Picture(side: 56, radius: 8)
    private let veil = PlayingVeil(tall: 21)
    private let name = UILabel()
    private let about = UILabel()
    private var id = ""

    override init(style: CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        accessoryType = .disclosureIndicator
        name.font = .rounded(16, .regular, style: .body)
        about.font = .rounded(13, .regular, style: .footnote)
        about.textColor = .secondaryLabel
        let text = UIStackView(arrangedSubviews: [name, about])
        text.axis = .vertical
        text.spacing = 2
        cover.add(veil)
        veil.fill(cover)
        contentView.add(cover, text)
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(
                equalTo: contentView.leadingAnchor, constant: Look.margin),
            cover.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            cover.widthAnchor.constraint(equalToConstant: 56),
            cover.heightAnchor.constraint(equalToConstant: 56),
            text.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 12),
            text.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -8),
            text.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ card: Card, round: Bool) {
        id = card.id
        cover.layer.cornerRadius = round ? 28 : 8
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
