// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// A system sheet: buttons side by side for what is done most, and rows in
/// groups, with a line between the groups. What a row does begins once the sheet is gone: it may open another one.
final class RowsSheet: UITableViewController {
    struct Row {
        var title: String
        /// What exactly, at the other end of the row.
        var value: String?
        var symbol: String
        /// Leads to a page or to a choice.
        var leads = false
        var red = false
        var enabled = true
        var act: () -> Void
    }

    private static let row: CGFloat = 42
    private static let gap: CGFloat = 13
    private static let tile: CGFloat = 58
    private let head: UIView
    private let headHeight: CGFloat
    private let tiles: [Row]
    private let groups: [[Row]]

    init(head: UIView, height: CGFloat, tiles: [Row] = [], groups: [[Row]]) {
        self.head = head
        headHeight = height
        self.tiles = tiles
        self.groups = groups.filter { !$0.isEmpty }
        super.init(style: .grouped)
        modalPresentationStyle = .pageSheet
        let tall =
            height + (tiles.isEmpty ? 0 : Self.tile + 6)
            + CGFloat(groups.joined().count) * Self.row
            + CGFloat(self.groups.count) * Self.gap + 8
        sheetPresentationController?.detents = [
            .custom { min(tall, $0.maximumDetentValue) }
        ]
        sheetPresentationController?.prefersGrabberVisible = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        // The sheet's own glass is the ground.
        view.backgroundColor = Self.sheetGround
        tableView.separatorStyle = .none
        tableView.sectionHeaderTopPadding = 0
        tableView.rowHeight = Self.row
        tableView.alwaysBounceVertical = false
        tableView.contentInsetAdjustmentBehavior = .automatic
        tableView.register(RowCell.self, forCellReuseIdentifier: "row")
        tableView.tableHeaderView = top()
    }

    /// The song or the title, and the buttons under it.
    private func top() -> UIView {
        let top = UIView()
        let height = headHeight + (tiles.isEmpty ? 0 : Self.tile + 6)
        top.frame = CGRect(x: 0, y: 0, width: 390, height: height)
        let row = UIStackView(arrangedSubviews: tiles.map(button))
        row.spacing = 8
        row.distribution = .fillEqually
        top.add(head, row)
        let end = row.trailingAnchor.constraint(equalTo: top.trailingAnchor, constant: -20)
        end.priority = .init(999)
        NSLayoutConstraint.activate([
            head.topAnchor.constraint(equalTo: top.topAnchor),
            head.leadingAnchor.constraint(equalTo: top.leadingAnchor),
            head.trailingAnchor.constraint(equalTo: top.trailingAnchor),
            head.heightAnchor.constraint(equalToConstant: headHeight),
            row.topAnchor.constraint(equalTo: head.bottomAnchor),
            row.leadingAnchor.constraint(equalTo: top.leadingAnchor, constant: 20),
            row.heightAnchor.constraint(equalToConstant: Self.tile),
            end,
        ])
        return top
    }

    private func button(_ tile: Row) -> UIButton {
        var look = UIButton.Configuration.plain()
        look.title = tile.title
        look.image = UIImage(systemName: tile.symbol)
        look.imagePlacement = .top
        look.imagePadding = 5
        look.contentInsets = .init(top: 0, leading: 2, bottom: 0, trailing: 2)
        look.baseForegroundColor = .label
        look.preferredSymbolConfigurationForImage = .init(pointSize: 17, weight: .medium)
        look.titleLineBreakMode = .byTruncatingTail
        look.titleTextAttributesTransformer = .init { old in
            var new = old
            new.font = .rounded(11.5, .medium, style: .caption1)
            return new
        }
        look.background.backgroundColor = .label.withAlphaComponent(0.08)
        look.background.cornerRadius = 14
        look.cornerStyle = .fixed
        let button = UIButton(configuration: look)
        button.isEnabled = tile.enabled
        button.addAction(
            UIAction { [weak self] _ in self?.leave(for: tile) }, for: .primaryActionTriggered)
        return button
    }

    private func leave(for row: Row) {
        view.isUserInteractionEnabled = false
        dismiss(animated: true, completion: row.act)
    }

    override func numberOfSections(in table: UITableView) -> Int { groups.count }

    override func tableView(_ table: UITableView, numberOfRowsInSection group: Int) -> Int {
        groups[group].count
    }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell = table.dequeueReusableCell(withIdentifier: "row", for: place) as! RowCell
        let row = groups[place.section][place.row]
        cell.show(row)
        cell.accessibilityTraits = row.enabled ? .button : [.button, .notEnabled]
        cell.configurationUpdateHandler = { cell, state in
            var ground = UIBackgroundConfiguration.clear()
            if state.isHighlighted || state.isSelected {
                ground.backgroundColor = .label.withAlphaComponent(0.08)
                ground.cornerRadius = 14
                ground.backgroundInsets = .init(top: 0, leading: 10, bottom: 0, trailing: 10)
            }
            cell.backgroundConfiguration = ground
        }
        return cell
    }

    /// The line above a group: also under the names at the top.
    override func tableView(_ table: UITableView, viewForHeaderInSection group: Int) -> UIView? {
        let space = UIView()
        let line = UIView()
        line.backgroundColor = .separator
        space.add(line)
        NSLayoutConstraint.activate([
            line.leadingAnchor.constraint(equalTo: space.leadingAnchor, constant: 20),
            line.trailingAnchor.constraint(equalTo: space.trailingAnchor, constant: -20),
            line.centerYAnchor.constraint(equalTo: space.centerYAnchor),
            line.heightAnchor.constraint(
                equalToConstant: 1 / max(traitCollection.displayScale, 1)),
        ])
        return space
    }

    override func tableView(_ table: UITableView, heightForHeaderInSection group: Int) -> CGFloat {
        Self.gap
    }

    override func tableView(_ table: UITableView, heightForFooterInSection group: Int) -> CGFloat {
        .leastNonzeroMagnitude
    }

    override func tableView(_ table: UITableView, viewForFooterInSection group: Int) -> UIView? {
        nil
    }

    override func tableView(
        _ table: UITableView, willSelectRowAt place: IndexPath
    ) -> IndexPath? {
        groups[place.section][place.row].enabled ? place : nil
    }

    override func tableView(
        _ table: UITableView, shouldHighlightRowAt place: IndexPath
    ) -> Bool { groups[place.section][place.row].enabled }

    override func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        leave(for: groups[place.section][place.row])
    }
}

private final class RowCell: UITableViewCell {
    private let sign = UIImageView()
    private let name = UILabel()
    private let value = UILabel()
    private let way = UIImageView(image: UIImage(systemName: "chevron.right"))

    override init(style: CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        sign.contentMode = .center
        sign.preferredSymbolConfiguration = .init(pointSize: 16.5)
        name.font = .rounded(16, .regular, style: .body)
        value.font = .rounded(14.5, .regular, style: .subheadline)
        value.textColor = .secondaryLabel
        value.textAlignment = .right
        way.tintColor = .tertiaryLabel
        way.preferredSymbolConfiguration = .init(pointSize: 11.5, weight: .semibold)
        // A long name gives way to what the row does.
        name.setContentCompressionResistancePriority(.init(760), for: .horizontal)
        name.setContentHuggingPriority(.init(760), for: .horizontal)
        for axis in [NSLayoutConstraint.Axis.horizontal, .vertical] {
            way.setContentHuggingPriority(.required, for: axis)
            way.setContentCompressionResistancePriority(.required, for: axis)
        }
        let end = UIStackView(arrangedSubviews: [value, way])
        end.spacing = 7
        end.alignment = .center
        contentView.add(sign, name, end)
        NSLayoutConstraint.activate([
            sign.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            sign.widthAnchor.constraint(equalToConstant: 26),
            sign.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            name.leadingAnchor.constraint(equalTo: sign.trailingAnchor, constant: 13),
            name.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            end.leadingAnchor.constraint(
                greaterThanOrEqualTo: name.trailingAnchor, constant: 14),
            end.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),
            end.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ row: RowsSheet.Row) {
        name.text = row.title
        name.textColor = !row.enabled ? .tertiaryLabel : row.red ? .systemRed : .label
        sign.image = UIImage(systemName: row.symbol)
        sign.tintColor = name.textColor
        value.text = row.value
        value.isHidden = row.value == nil
        way.isHidden = !row.leads
        isAccessibilityElement = true
        accessibilityLabel = [row.title, row.value].compactMap { $0 }.joined(separator: ", ")
    }
}

/// The song a sheet is about.
private final class SongHead: UIView {
    static let height: CGFloat = 88

    init(_ song: Song) {
        super.init(frame: .zero)
        let cover = Picture(side: 52, radius: 9)
        cover.show(song.coverUrl)
        let name = UILabel()
        name.text = song.title
        name.font = .rounded(17, .semibold, style: .headline)
        let artist = UILabel()
        artist.text = song.artist
        artist.font = .rounded(14, .regular, style: .subheadline)
        artist.textColor = .secondaryLabel
        let explicit = UIImageView(image: UIImage(systemName: "e.square.fill"))
        explicit.tintColor = .tertiaryLabel
        explicit.preferredSymbolConfiguration = .init(pointSize: 13)
        explicit.isHidden = !song.explicit
        let time = UILabel()
        time.text = Look.time(Double(song.seconds))
        time.font = .monospacedDigitSystemFont(ofSize: 13.5, weight: .regular)
        time.textColor = .secondaryLabel
        for view in [explicit, time] {
            view.setContentHuggingPriority(.required, for: .horizontal)
            view.setContentCompressionResistancePriority(.required, for: .horizontal)
        }
        let title = UIStackView(arrangedSubviews: [name, explicit])
        title.spacing = 6
        title.alignment = .center
        let text = UIStackView(arrangedSubviews: [title, artist])
        text.axis = .vertical
        text.alignment = .leading
        text.spacing = 2
        add(cover, text, time)
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 20),
            cover.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
            cover.widthAnchor.constraint(equalToConstant: 52),
            cover.heightAnchor.constraint(equalToConstant: 52),
            text.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 14),
            text.centerYAnchor.constraint(equalTo: cover.centerYAnchor),
            text.trailingAnchor.constraint(
                lessThanOrEqualTo: time.leadingAnchor, constant: -12),
            time.centerYAnchor.constraint(equalTo: cover.centerYAnchor),
        ])
        let end = time.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -20)
        end.priority = .init(999)
        end.isActive = true
    }

    required init?(coder: NSCoder) { fatalError() }
}

private final class TitleHead: UIView {
    static let height: CGFloat = 62

    init(_ title: String) {
        super.init(frame: .zero)
        let name = UILabel()
        name.text = title
        name.font = .rounded(17, .semibold, style: .headline)
        add(name)
        NSLayoutConstraint.activate([
            name.centerXAnchor.constraint(equalTo: centerXAnchor),
            name.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }
}

extension Store {
    /// The three dots of a song.
    func showActions(_ place: Place, over controller: UIViewController?) {
        guard let controller, let menu = core.songActions(place: place) else { return }
        buzz(.light)
        let song = menu.song
        let id = song.id
        weak let host = controller
        typealias Row = RowsSheet.Row

        /// Does it, and says so or why not.
        func run(_ done: String?, _ symbol: String, _ work: @escaping (VkFast) async throws -> Void)
        {
            Task {
                do {
                    try await work(self.core)
                    if let done { Notice.show(done, symbol) }
                } catch { self.report(error, over: host) }
            }
        }

        let tiles = [
            Row(
                title: say("Следующим", "Play next"),
                symbol: "text.line.first.and.arrowtriangle.forward", enabled: !song.unavailable
            ) {
                self.core.queueSong(song: id, last: false, added: menu.added)
                Notice.show(
                    say("Играет следующим", "Plays next"),
                    "text.line.first.and.arrowtriangle.forward")
            },
            Row(
                title: say("В очередь", "Add to queue"), symbol: "text.append",
                enabled: !song.unavailable
            ) {
                self.core.queueSong(song: id, last: true, added: menu.added)
                Notice.show(say("Добавлено в очередь", "Added to queue"), "text.append")
            },
            Row(
                title: say("В плейлист", "To playlist"), symbol: "plus.circle"
            ) { [weak host] in
                let picker = UINavigationController(rootViewController: PlaylistPicker(song: id))
                picker.sheetPresentationController?.detents = [.medium(), .large()]
                picker.sheetPresentationController?.prefersGrabberVisible = true
                host?.present(picker, animated: true)
            },
            Row(
                title: say("Скачать", "Download"), symbol: "arrow.down.circle",
                enabled: !song.unavailable
            ) {
                Notice.show(say("Скачиваем трек…", "Downloading the track…"), "arrow.down.circle")
                run(
                    say("Сохранено в «Файлы»", "Saved to Files"), "checkmark.circle"
                ) { core in
                    var cover: Data?
                    if let address = try? await core.songCover(song: id) {
                        cover = await Pictures.shared.whole(address)
                    }
                    try await core.downloadSong(song: id, cover: cover)
                }
            },
        ]

        var music = [
            Row(
                title: song.liked
                    ? say("Удалить из библиотеки", "Remove from library")
                    : say("Добавить в библиотеку", "Add to library"),
                symbol: song.liked ? "heart.fill" : "heart"
            ) { run(nil, "") { try await $0.likeSong(song: id) } },
            Row(
                title: menu.disliked
                    ? say("Убрать из «Не нравится»", "Remove dislike")
                    : say("Не нравится", "Dislike"),
                symbol: menu.disliked ? "hand.thumbsdown.fill" : "hand.thumbsdown",
                enabled: !song.unavailable
            ) {
                run(
                    menu.disliked
                        ? say("Убрано из «Не нравится»", "Dislike removed")
                        : say("Отмечено «Не нравится»", "Marked as disliked"),
                    "hand.thumbsdown"
                ) { try await $0.dislikeSong(song: id, dislike: !menu.disliked) }
            },
        ]
        if let added = menu.added {
            music.append(
                Row(
                    title: say("Убрать из очереди", "Remove from queue"),
                    symbol: "text.badge.minus"
                ) { self.core.removeUpcoming(added: added) })
        }
        if let page = menu.ownPage {
            music.append(
                Row(
                    title: say("Удалить из плейлиста", "Remove from playlist"),
                    symbol: "minus.circle", red: true
                ) { [weak host] in
                    let ask = UIAlertController(
                        title: say("Удалить трек из плейлиста?", "Remove from the playlist?"),
                        message: song.title, preferredStyle: .alert)
                    ask.addAction(UIAlertAction(title: say("Отмена", "Cancel"), style: .cancel))
                    ask.addAction(
                        UIAlertAction(title: say("Удалить", "Remove"), style: .destructive) { _ in
                            run(nil, "") {
                                try await $0.removeFromPlaylist(song: id, playlist: page)
                                self.loadShelves(over: nil)
                            }
                        })
                    host?.present(ask, animated: true)
                })
        }

        let toArtist = say("К исполнителю", "Go to artist")
        var places = menu.artists.map { artist in
            Row(title: toArtist, value: artist.title, symbol: "music.mic", leads: true) {
                self.open(artist)
            }
        }
        // So many would push everything else off the sheet.
        if places.count > 4 {
            places = [
                Row(
                    title: toArtist, value: String(menu.artists.count), symbol: "music.mic",
                    leads: true
                ) { [weak host] in self.open(oneOf: menu.artists, over: host) }
            ]
        }
        places += [
            menu.album.map { album in
                Row(
                    title: say("К альбому", "Go to album"), value: album,
                    symbol: "square.stack", leads: true
                ) { [weak host] in self.openAlbum(of: menu, over: host) }
            }
                ?? Row(
                    title: say("Найти в поиске", "Find in search"),
                    symbol: "magnifyingglass", leads: true
                ) { self.shell?.search(for: menu.find) },
            Row(
                title: say("Микс по треку", "Track mix"),
                symbol: "dot.radiowaves.left.and.right"
            ) { [weak host] in self.playMix(by: id, over: host) },
        ]

        let files = [
            Row(title: say("Копировать ссылку", "Copy link"), symbol: "link") {
                guard let link = self.core.songLink(song: id) else { return }
                UIPasteboard.general.string = link
                Notice.show(say("Ссылка скопирована", "Link copied"), "link")
            },
            Row(title: say("Копировать данные", "Copy details"), symbol: "doc.on.doc") {
                UIPasteboard.general.string = menu.details
                Notice.show(say("Скопировано", "Copied"), "doc.on.doc")
            },
        ]

        controller.present(
            RowsSheet(
                head: SongHead(song), height: SongHead.height,
                tiles: tiles, groups: [music, places, files]), animated: true)
    }

    /// The artist's page; of several the listener picks one.
    func open(oneOf artists: [Card], over controller: UIViewController?) {
        if artists.count == 1 { return open(artists[0]) }
        guard !artists.isEmpty else { return }
        let rows = artists.map { artist in
            RowsSheet.Row(title: artist.title, symbol: "music.mic", leads: true) {
                self.open(artist)
            }
        }
        controller?.present(
            RowsSheet(
                head: TitleHead(say("К исполнителю", "Go to artist")),
                height: TitleHead.height, groups: [rows]), animated: true)
    }

    /// The album's page. A song without one is looked for instead: a proper
    /// release of it may be there.
    func openAlbum(of menu: SongActions, over controller: UIViewController?) {
        weak let host = controller
        Task {
            do {
                if let album = try await core.songAlbum(song: menu.song.id) {
                    open(album)
                } else {
                    shell?.search(for: menu.find)
                }
            } catch { report(error, over: host) }
        }
    }

    /// Opens the page of a card, from under the player too.
    func open(_ card: Card) { shell?.open(card) }

    private var shell: Shell? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.compactMap { $0.keyWindow?.rootViewController as? Shell }.first
    }
}

/// The listener's playlists, for a song to go into one of them.
private final class PlaylistPicker: UITableViewController {
    private let song: String
    private var playlists: [Card] = []

    init(song: String) {
        self.song = song
        super.init(style: .plain)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Добавить в плейлист", "Add to playlist")
        navigationItem.leftBarButtonItem = UIBarButtonItem(
            systemItem: .close,
            primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
        view.backgroundColor = Self.sheetGround
        tableView.separatorStyle = .none
        tableView.rowHeight = 62
        tableView.register(PlaylistCell.self, forCellReuseIdentifier: "playlist")
        load()
    }

    private func load() {
        contentUnavailableConfiguration = UIContentUnavailableConfiguration.loading()
        Task { [weak self] in
            do {
                let found = try await Store.shared.core.ownPlaylists()
                guard let self else { return }
                self.playlists = found
                self.tableView.reloadData()
                self.contentUnavailableConfiguration = nil
                if found.isEmpty {
                    self.tell(
                        say("Своих плейлистов пока нет", "No playlists of your own yet"))
                }
            } catch {
                if case Failure.SignedOut = error {
                    return Store.shared.report(error, over: self)
                }
                self?.tell(error.text, again: true)
            }
        }
    }

    private func tell(_ text: String, again: Bool = false) {
        var content = UIContentUnavailableConfiguration.empty()
        content.image = UIImage(systemName: "music.note.list")
        content.text = text
        if again {
            content.button = .pane()
            content.button.title = say("Повторить", "Try again")
            content.buttonProperties.primaryAction = UIAction { [weak self] _ in self?.load() }
        }
        contentUnavailableConfiguration = content
    }

    override func tableView(_ table: UITableView, numberOfRowsInSection: Int) -> Int {
        playlists.count
    }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell =
            table.dequeueReusableCell(withIdentifier: "playlist", for: place) as! PlaylistCell
        cell.show(playlists[place.row])
        return cell
    }

    override func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        let (song, playlist) = (song, playlists[place.row])
        weak let host = presentingViewController
        table.isUserInteractionEnabled = false
        dismiss(animated: true) {
            Task {
                do {
                    try await Store.shared.core.addToPlaylist(song: song, playlist: playlist.id)
                    Notice.show(
                        say(
                            "Добавлено в «\(playlist.title)»", "Added to “\(playlist.title)”"),
                        "checkmark.circle")
                    Store.shared.loadShelves(over: nil)
                } catch { Store.shared.report(error, over: host) }
            }
        }
    }
}

private final class PlaylistCell: UITableViewCell {
    private let cover = Picture(side: 48, radius: 8)
    private let name = UILabel()
    private let about = UILabel()

    override init(style: CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        name.font = .rounded(16, .regular, style: .body)
        about.font = .rounded(13, .regular, style: .footnote)
        about.textColor = .secondaryLabel
        let text = UIStackView(arrangedSubviews: [name, about])
        text.axis = .vertical
        text.spacing = 1
        contentView.add(cover, text)
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            cover.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            cover.widthAnchor.constraint(equalToConstant: 48),
            cover.heightAnchor.constraint(equalToConstant: 48),
            text.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 12),
            text.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),
            text.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ card: Card) {
        cover.show(card.coverUrl)
        name.text = card.title
        about.text = card.subtitle
        about.isHidden = card.subtitle.isEmpty
    }
}

/// A word at the top of the screen about what has just been done.
@MainActor
enum Notice {
    private static weak var shown: UIView?

    static func show(_ text: String, _ symbol: String) {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard let window = scenes.compactMap(\.keyWindow).first else { return }
        shown?.removeFromSuperview()
        let glass = Glass()
        glass.isUserInteractionEnabled = false
        let sign = UIImageView(image: UIImage(systemName: symbol))
        sign.tintColor = .label
        sign.preferredSymbolConfiguration = .init(pointSize: 14, weight: .semibold)
        sign.setContentHuggingPriority(.required, for: .horizontal)
        sign.setContentCompressionResistancePriority(.required, for: .horizontal)
        let label = UILabel()
        label.text = text
        label.font = .rounded(14.5, .medium, style: .subheadline)
        let row = UIStackView(arrangedSubviews: [sign, label])
        row.spacing = 8
        row.alignment = .center
        glass.contentView.add(row)
        window.add(glass)
        NSLayoutConstraint.activate([
            row.leadingAnchor.constraint(equalTo: glass.contentView.leadingAnchor, constant: 16),
            row.trailingAnchor.constraint(
                equalTo: glass.contentView.trailingAnchor, constant: -16),
            row.topAnchor.constraint(equalTo: glass.contentView.topAnchor, constant: 11),
            row.bottomAnchor.constraint(equalTo: glass.contentView.bottomAnchor, constant: -11),
            glass.centerXAnchor.constraint(equalTo: window.centerXAnchor),
            glass.widthAnchor.constraint(
                lessThanOrEqualTo: window.widthAnchor, constant: -48),
            glass.topAnchor.constraint(
                equalTo: window.safeAreaLayoutGuide.topAnchor, constant: 6),
        ])
        shown = glass
        window.layoutIfNeeded()
        // It comes from over the edge: faded, glass would stop being glass.
        let away = CGAffineTransform(translationX: 0, y: -glass.frame.maxY - 20)
        glass.transform = away
        UIView.animate(springDuration: 0.45, bounce: 0.15) { glass.transform = .identity }
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        UIAccessibility.post(notification: .announcement, argument: text)
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.2) { [weak glass] in
            UIView.animate(withDuration: 0.3, delay: 0, options: .curveEaseIn) {
                glass?.transform = away
            } completion: { _ in
                glass?.removeFromSuperview()
            }
        }
    }
}
