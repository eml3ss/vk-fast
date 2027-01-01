// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// A playlist or an album under its cover, or a plain list of an artist's songs.
final class PageController: UITableViewController, CardScreen {
    let card: Card
    private var songs: [Song] = []
    private var followed: Bool?
    private let header: PageHeader
    private let glow = CoverGlow()
    private var veil: TopVeil?
    /// The bar names it, and there is no cover of its own to show.
    private let plain: Bool

    init(card: Card) {
        self.card = card
        plain = card.id.hasPrefix("popular:") || card.id.hasPrefix("liked:")
        header = PageHeader(card: card, plain: plain)
        super.init(style: .plain)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        navigationItem.largeTitleDisplayMode = .never
        veil = TopVeil(over: tableView)
        clearBar()
        view.backgroundColor = .systemBackground
        tableView.register(SongCell.self, forCellReuseIdentifier: "song")
        tableView.rowHeight = SongCell.height
        tableView.separatorStyle = .none
        header.play.addAction(
            UIAction { [weak self] _ in
                guard let self else { return }
                Store.shared.play(.page(self.card.id), over: self)
            }, for: .primaryActionTriggered)
        header.shuffle.addAction(
            UIAction { [weak self] _ in
                guard let self else { return }
                Store.shared.shuffle(page: self.card.id, over: self)
            }, for: .primaryActionTriggered)
        header.follow.addAction(
            UIAction { [weak self] _ in self?.toggleFollow() }, for: .primaryActionTriggered)
        tableView.tableHeaderView = header
        tableView.tableFooterView = UIView()
        if plain {
            title = card.title
        } else {
            tableView.insertSubview(glow, at: 0)
            header.colored = { [weak self] in self?.glow.show($0) }
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(pageChanged), name: .pageChanged, object: nil)
        NotificationCenter.default.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        load()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        fit(header)
        if !plain { glow.lay(in: tableView, height: header.frame.height) }
    }

    override func scrollViewDidScroll(_ scroll: UIScrollView) {
        if !plain { glow.lay(in: scroll, height: header.frame.height) }
    }

    private func load() {
        tableView.tableFooterView = UIView()
        header.wheel.startAnimating()
        Task { [weak self, id = card.id] in
            do {
                let page = try await Store.shared.core.openPage(id: id)
                guard let self else { return }
                self.show(page)
                if page.canFollow { self.loadFollowed() }
            } catch {
                guard let self else { return }
                if case Failure.SignedOut = error {
                    Store.shared.report(error, over: self)
                } else {
                    self.showProblem(error.text)
                }
            }
            self?.header.wheel.stopAnimating()
            self?.showPlayback()
        }
    }

    private func show(_ page: Page) {
        songs = page.songs
        if plain { show(subtitle: page.subtitle) } else { header.show(page) }
        tableView.reloadData()
        view.setNeedsLayout()
    }

    /// More songs came, or one of them was liked.
    @objc private func pageChanged(_ note: Notification) {
        guard note.object as? String == card.id, let page = Store.shared.core.page(id: card.id)
        else { return }
        show(page)
        showPlayback()
    }

    private func loadFollowed() {
        Task { [weak self, id = card.id] in
            // Without the answer there is no heart to press.
            let followed = try? await Store.shared.core.pageFollowed(id: id)
            self?.followed = followed
            self?.header.show(followed: followed)
        }
    }

    private func toggleFollow() {
        guard let old = followed else { return }
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        followed = !old
        header.show(followed: !old)
        header.follow.isUserInteractionEnabled = false
        Task { [weak self, id = card.id] in
            do {
                try await Store.shared.core.followPage(id: id, follow: !old)
                Store.shared.loadShelves(over: nil)
            } catch {
                self?.followed = old
                self?.header.show(followed: old)
                Store.shared.report(error, over: self)
            }
            self?.header.follow.isUserInteractionEnabled = true
        }
    }

    private func showProblem(_ text: String) {
        let state = StateView { [weak self] in self?.load() }
        state.show(text)
        state.isLayoutMarginsRelativeArrangement = true
        state.layoutMargins = .init(top: 24, left: 32, bottom: 24, right: 32)
        state.frame = CGRect(x: 0, y: 0, width: tableView.bounds.width, height: 180)
        tableView.tableFooterView = state
    }

    @objc private func showPlayback() {
        header.follow(card.id, ready: !songs.isEmpty)
        for cell in tableView.visibleCells { (cell as? SongCell)?.showPlayback() }
    }

    override func tableView(_ table: UITableView, numberOfRowsInSection: Int) -> Int {
        songs.count
    }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell = table.dequeueReusableCell(withIdentifier: "song", for: place) as! SongCell
        let song = songs[place.row]
        cell.show(song) { [weak self, id = card.id] in
            Store.shared.showActions(.page(id: id, song: song.id), over: self)
        }
        return cell
    }

    override func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        table.deselectRow(at: place, animated: true)
        let song = songs[place.row]
        guard !song.unavailable else { return }
        if Store.shared.now.song?.id == song.id, Store.shared.now.from == card.id {
            Store.shared.toggle()
        } else {
            SystemControls.shared.activate()
            Store.shared.core.playFrom(id: card.id, index: UInt32(place.row))
        }
    }
}

/// The cover, the names and the buttons.
private final class PageHeader: UIView {
    let play = UIButton(configuration: .accentPane())
    let shuffle = UIButton(configuration: .pane())
    let wheel = UIActivityIndicatorView(style: .medium)
    private let cover = Picture(side: 220, radius: 18)
    /// Adds the page to the listener's music.
    let follow = UIButton(configuration: .pane())
    private let details = UILabel()
    private let name = UILabel()
    private let about = UILabel()
    /// Told the colour of the cover once it is here.
    var colored: ((UIColor?) -> Void)? {
        didSet { colored?(cover.image?.mainColor) }
    }

    init(card: Card, plain: Bool) {
        super.init(frame: CGRect(x: 0, y: 0, width: 390, height: plain ? 72 : 420))
        guard !plain else {
            buildPlain()
            return
        }
        cover.changed = { [weak self] in self?.colored?($0?.mainColor) }
        name.font = .rounded(20, .bold, style: .title3)
        about.font = .rounded(15, .regular, style: .subheadline)
        about.textColor = .secondaryLabel
        details.font = .rounded(12.75, .regular, style: .footnote)
        // Fainter it would be lost on the cover's colour.
        details.textColor = .secondaryLabel
        for label in [name, about, details] {
            label.textAlignment = .center
            label.numberOfLines = 2
        }
        play.configuration?.title = say("Слушать", "Play")
        play.configuration?.image = UIImage(systemName: "play.fill")
        shuffle.configuration?.title = say("Перемешать", "Shuffle")
        shuffle.configuration?.image = UIImage(systemName: "shuffle")
        for button in [play, shuffle] {
            button.configuration?.imagePadding = 6
            button.configuration?.preferredSymbolConfigurationForImage = .init(pointSize: 14)
            button.configuration?.titleLineBreakMode = .byTruncatingTail
            button.isEnabled = false
        }
        follow.configuration?.cornerStyle = .capsule
        follow.configuration?.contentInsets = .zero
        follow.configuration?.preferredSymbolConfigurationForImage = .init(
            pointSize: 17, weight: .semibold)
        show(followed: nil)
        let pair = UIStackView(arrangedSubviews: [play, shuffle])
        pair.distribution = .fillEqually
        pair.spacing = 10
        let buttons = UIStackView(arrangedSubviews: [pair, follow])
        buttons.spacing = 10
        add(cover, name, about, details, buttons, wheel)
        let width = cover.widthAnchor.constraint(equalTo: widthAnchor, multiplier: 0.52)
        width.priority = .defaultHigh
        let foot = buttons.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -14)
        foot.priority = .defaultHigh
        NSLayoutConstraint.activate([
            width,
            cover.widthAnchor.constraint(lessThanOrEqualToConstant: 230),
            cover.heightAnchor.constraint(equalTo: cover.widthAnchor),
            cover.centerXAnchor.constraint(equalTo: centerXAnchor),
            cover.topAnchor.constraint(equalTo: topAnchor, constant: 8),
            name.topAnchor.constraint(equalTo: cover.bottomAnchor, constant: 14),
            name.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Look.margin),
            name.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -Look.margin),
            about.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 2),
            about.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            about.trailingAnchor.constraint(equalTo: name.trailingAnchor),
            details.topAnchor.constraint(equalTo: about.bottomAnchor, constant: 4),
            details.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            details.trailingAnchor.constraint(equalTo: name.trailingAnchor),
            follow.widthAnchor.constraint(equalToConstant: 46),
            buttons.topAnchor.constraint(equalTo: details.bottomAnchor, constant: 16),
            buttons.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            buttons.trailingAnchor.constraint(equalTo: name.trailingAnchor),
            buttons.heightAnchor.constraint(equalToConstant: 46),
            foot,
            wheel.centerXAnchor.constraint(equalTo: centerXAnchor),
            wheel.topAnchor.constraint(equalTo: bottomAnchor, constant: 30),
        ])
        show(title: card.title, about: card.subtitle, cover: card.coverUrl)
    }

    required init?(coder: NSCoder) { fatalError() }

    /// One button over the songs.
    private func buildPlain() {
        shuffle.configuration?.title = say("Перемешать", "Shuffle")
        shuffle.configuration?.image = UIImage(systemName: "shuffle")
        shuffle.configuration?.imagePadding = 8
        shuffle.configuration?.cornerStyle = .capsule
        shuffle.configuration?.baseForegroundColor = Look.accent
        shuffle.configuration?.preferredSymbolConfigurationForImage = .init(
            pointSize: 15, weight: .semibold)
        shuffle.configuration?.titleTextAttributesTransformer = .init { old in
            var new = old
            new.font = .rounded(16, .semibold, style: .body)
            return new
        }
        shuffle.isEnabled = false
        add(shuffle, wheel)
        let foot = shuffle.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12)
        let end = shuffle.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -Look.margin)
        for late in [foot, end] { late.priority = .init(999) }
        NSLayoutConstraint.activate([
            shuffle.topAnchor.constraint(equalTo: topAnchor, constant: 10),
            shuffle.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Look.margin),
            shuffle.heightAnchor.constraint(equalToConstant: 48),
            end, foot,
            wheel.centerXAnchor.constraint(equalTo: centerXAnchor),
            wheel.topAnchor.constraint(equalTo: bottomAnchor, constant: 30),
        ])
    }

    func show(_ page: Page) {
        show(title: page.title, about: page.subtitle, cover: page.coverUrl)
        details.text = page.details
    }

    /// A full heart: it is in the listener's music. Unknown, there is none.
    func show(followed: Bool?) {
        follow.isHidden = followed == nil
        let full = followed == true
        follow.configuration?.image = UIImage(systemName: full ? "heart.fill" : "heart")
        follow.configuration?.baseForegroundColor = full ? .systemPink : .label
        follow.accessibilityLabel =
            full
            ? say("Убрать из библиотеки", "Remove from library")
            : say("В библиотеку", "Add to library")
    }

    private func show(title: String, about text: String, cover address: String?) {
        name.text = title
        about.text = text
        if let address { cover.show(address) }
    }

    func follow(_ id: String, ready: Bool) {
        let store = Store.shared
        play.isEnabled = ready
        shuffle.isEnabled = ready
        let waits = store.starting == id
        let plays = store.now.from == id && store.now.status == .playing
        play.configuration?.showsActivityIndicator = waits
        play.configuration?.title = plays ? say("Пауза", "Pause") : say("Слушать", "Play")
        play.configuration?.image =
            waits ? nil : UIImage(systemName: plays ? "pause.fill" : "play.fill")
    }
}

/// A track in a list.
final class SongCell: UITableViewCell {
    static let height: CGFloat = 59

    private let face = SongFace(margin: Look.margin)

    override init(style: CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        contentView.add(face)
        face.fill(contentView)
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ song: Song, playable: Bool = true, more act: @escaping () -> Void) {
        face.show(song, playable: playable, more: act)
    }

    func showPlayback() { face.showPlayback() }
}

/// The cover, the names, the time and the three dots of a track.
final class SongFace: UIView {
    /// Fainter when VK does not let it be played.
    private(set) var strength: CGFloat = 1

    private let cover = Picture(side: 50, radius: 7)
    private let veil = PlayingVeil(tall: 20)
    private let name = UILabel()
    private let artist = UILabel()
    /// Words of the song it was found by, after the artists.
    private let quote = UILabel()
    private var beforeQuote: NSLayoutConstraint?
    private let time = UILabel()
    private let more = UIButton(configuration: .plain())
    private let explicit = UIImageView(image: UIImage(systemName: "e.square.fill"))
    private var id = ""
    private var act: (() -> Void)?

    /// `margin`: to both sides of it.
    init(margin: CGFloat) {
        super.init(frame: .zero)
        name.font = .rounded(15.5, .regular, style: .body)
        artist.font = .rounded(12.75, .regular, style: .footnote)
        artist.textColor = .secondaryLabel
        time.font = .monospacedDigitSystemFont(ofSize: 12.75, weight: .regular)
        time.textColor = .secondaryLabel
        explicit.tintColor = .tertiaryLabel
        explicit.preferredSymbolConfiguration = .init(pointSize: 11)
        quote.font = artist.font
        // Between the artists and the title: what the song was found by.
        quote.textColor = .label.withAlphaComponent(0.78)
        // Both whole where there is room; otherwise long names leave the words
        // more than half of the line.
        artist.setContentHuggingPriority(.init(748), for: .horizontal)
        artist.setContentCompressionResistancePriority(.init(730), for: .horizontal)
        quote.setContentCompressionResistancePriority(.init(740), for: .horizontal)
        let second = UIStackView(arrangedSubviews: [explicit, artist, quote])
        second.spacing = 4
        second.alignment = .center
        for view in [time, explicit] {
            view.setContentCompressionResistancePriority(.required, for: .horizontal)
            view.setContentHuggingPriority(.required, for: .horizontal)
        }
        cover.add(veil)
        veil.fill(cover)
        more.configuration?.image = UIImage(systemName: "ellipsis")
        more.configuration?.baseForegroundColor = .secondaryLabel
        more.configuration?.contentInsets = .zero
        more.addAction(UIAction { [weak self] _ in self?.act?() }, for: .primaryActionTriggered)
        more.accessibilityLabel = say("Ещё", "More")
        let tail = UIStackView(arrangedSubviews: [time, more])
        tail.alignment = .center
        tail.spacing = 2
        add(cover, name, second, tail)
        let room = UILayoutGuide()
        addLayoutGuide(room)
        let least = artist.widthAnchor.constraint(
            greaterThanOrEqualTo: room.widthAnchor, multiplier: 0.4)
        least.priority = .init(745)
        beforeQuote = least
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(
                equalTo: leadingAnchor, constant: margin),
            cover.centerYAnchor.constraint(equalTo: centerYAnchor),
            cover.widthAnchor.constraint(equalToConstant: 50),
            cover.heightAnchor.constraint(equalToConstant: 50),
            name.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 12),
            name.bottomAnchor.constraint(equalTo: centerYAnchor, constant: 1),
            name.trailingAnchor.constraint(
                lessThanOrEqualTo: tail.leadingAnchor, constant: -10),
            second.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            second.topAnchor.constraint(equalTo: centerYAnchor, constant: 3),
            second.trailingAnchor.constraint(
                lessThanOrEqualTo: tail.leadingAnchor, constant: -10),
            room.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            room.trailingAnchor.constraint(equalTo: tail.leadingAnchor, constant: -10),
            more.widthAnchor.constraint(equalToConstant: 38),
            more.heightAnchor.constraint(equalToConstant: 44),
            // The dots end level with the cards, not their touch area.
            tail.trailingAnchor.constraint(
                equalTo: trailingAnchor, constant: -margin + 10),
            tail.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    /// `more`: what the three dots do. What waits in the queue is not `playable`: the same song again there
    /// is not the one that plays.
    /// `quote`: the words it was found by.
    func show(
        _ song: Song, playable: Bool = true, quote words: String? = nil,
        more act: @escaping () -> Void
    ) {
        id = playable ? song.id : ""
        self.act = act
        cover.show(song.coverUrl)
        name.text = song.title
        artist.text = song.artist
        let line = words?.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        quote.text = line.map { say("· «\($0)»", "· “\($0)”") }
        quote.isHidden = line == nil
        beforeQuote?.isActive = line != nil
        time.text = Look.time(Double(song.seconds))
        explicit.isHidden = !song.explicit
        strength = song.unavailable ? 0.4 : 1
        alpha = strength
        showPlayback()
    }

    func showPlayback() {
        let now = Store.shared.now
        let current = !id.isEmpty && now.song?.id == id
        name.textColor = current ? Look.accent : .label
        veil.show(current, of: id)
    }
}
