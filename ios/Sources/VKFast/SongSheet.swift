// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// A system sheet of rows in groups, with a line between the groups. What a
/// row does begins once the sheet is gone: it may open another one.
final class RowsSheet: UITableViewController {
    struct Row {
        var title: String
        var symbol: String
        var red = false
        var enabled = true
        var act: () -> Void
    }

    private static let row: CGFloat = 46
    private static let gap: CGFloat = 13
    private let head: UIView
    private let headHeight: CGFloat
    private let groups: [[Row]]

    init(head: UIView, height: CGFloat, groups: [[Row]]) {
        self.head = head
        headHeight = height
        self.groups = groups.filter { !$0.isEmpty }
        super.init(style: .grouped)
        modalPresentationStyle = .pageSheet
        let tall =
            height + CGFloat(groups.joined().count) * Self.row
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
        view.backgroundColor = .clear
        tableView.separatorStyle = .none
        tableView.sectionHeaderTopPadding = 0
        tableView.rowHeight = Self.row
        tableView.alwaysBounceVertical = false
        tableView.contentInsetAdjustmentBehavior = .automatic
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "row")
        head.frame = CGRect(x: 0, y: 0, width: 390, height: headHeight)
        tableView.tableHeaderView = head
    }

    override func numberOfSections(in table: UITableView) -> Int { groups.count }

    override func tableView(_ table: UITableView, numberOfRowsInSection group: Int) -> Int {
        groups[group].count
    }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell = table.dequeueReusableCell(withIdentifier: "row", for: place)
        let row = groups[place.section][place.row]
        var content = cell.defaultContentConfiguration()
        content.text = row.title
        content.textProperties.font = .rounded(16.5, .regular, style: .body)
        content.textProperties.color =
            !row.enabled ? .tertiaryLabel : row.red ? .systemRed : .label
        content.textProperties.numberOfLines = 1
        content.image = UIImage(systemName: row.symbol)
        content.imageProperties.tintColor = content.textProperties.color
        content.imageProperties.preferredSymbolConfiguration = .init(pointSize: 18)
        content.imageProperties.reservedLayoutSize = CGSize(width: 28, height: 28)
        content.imageToTextPadding = 14
        content.directionalLayoutMargins = .init(top: 0, leading: 20, bottom: 0, trailing: 20)
        cell.contentConfiguration = content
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
        let act = groups[place.section][place.row].act
        table.isUserInteractionEnabled = false
        dismiss(animated: true, completion: act)
    }
}

/// The song a sheet is about.
private final class SongHead: UIView {
    static let height: CGFloat = 92

    init(_ song: Song) {
        super.init(frame: .zero)
        let cover = Picture(side: 56, radius: 9)
        cover.show(song.coverUrl)
        let name = UILabel()
        name.text = song.title
        name.font = .rounded(17, .semibold, style: .headline)
        let artist = UILabel()
        artist.text = song.artist
        artist.font = .rounded(14, .regular, style: .subheadline)
        artist.textColor = .secondaryLabel
        let text = UIStackView(arrangedSubviews: [name, artist])
        text.axis = .vertical
        text.spacing = 2
        add(cover, text)
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 20),
            cover.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8),
            cover.widthAnchor.constraint(equalToConstant: 56),
            cover.heightAnchor.constraint(equalToConstant: 56),
            text.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 14),
            text.centerYAnchor.constraint(equalTo: cover.centerYAnchor),
        ])
        let end = text.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -20)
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

        var queue = [
            Row(
                title: say("Воспроизвести следующим", "Play next"),
                symbol: "text.line.first.and.arrowtriangle.forward", enabled: !song.unavailable
            ) {
                self.core.queueSong(song: id, last: false, added: menu.added)
                Notice.show(
                    say("Играет следующим", "Plays next"),
                    "text.line.first.and.arrowtriangle.forward")
            },
            Row(
                title: say("Добавить в очередь", "Add to queue"), symbol: "text.append",
                enabled: !song.unavailable
            ) {
                self.core.queueSong(song: id, last: true, added: menu.added)
                Notice.show(say("Добавлено в очередь", "Added to queue"), "text.append")
            },
        ]
        if let added = menu.added {
            queue.append(
                Row(
                    title: say("Убрать из очереди", "Remove from queue"),
                    symbol: "text.badge.minus"
                ) { self.core.removeUpcoming(added: added) })
        }

        var music = [
            Row(
                title: song.liked
                    ? say("Удалить из библиотеки", "Remove from library")
                    : say("Добавить в библиотеку", "Add to library"),
                symbol: song.liked ? "heart.fill" : "heart"
            ) { run(nil, "") { try await $0.likeSong(song: id) } },
            Row(
                title: say("Добавить в плейлист", "Add to playlist"), symbol: "plus.circle"
            ) { [weak host] in
                let picker = UINavigationController(rootViewController: PlaylistPicker(song: id))
                picker.sheetPresentationController?.detents = [.medium(), .large()]
                picker.sheetPresentationController?.prefersGrabberVisible = true
                host?.present(picker, animated: true)
            },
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

        let places = [
            Row(
                title: say("Микс по треку", "Go to track mix"),
                symbol: "dot.radiowaves.left.and.right"
            ) { [weak host] in self.playMix(by: id, over: host) },
            Row(
                title: say("К исполнителю", "Go to artist"), symbol: "music.mic",
                enabled: !menu.artists.isEmpty
            ) { [weak host] in
                if menu.artists.count == 1 { return self.open(menu.artists[0]) }
                let rows = menu.artists.map { artist in
                    Row(title: artist.title, symbol: "music.mic") { self.open(artist) }
                }
                host?.present(
                    RowsSheet(
                        head: TitleHead(say("К исполнителю", "Go to artist")),
                        height: TitleHead.height, groups: [rows]), animated: true)
            },
            Row(title: say("К альбому", "Go to album"), symbol: "square.stack") {
                run(nil, "") { self.open(try await $0.songAlbum(song: id)) }
            },
        ]

        let files = [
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
                groups: [queue, music, places, files]), animated: true)
    }

    /// Opens the page of a card, from under the player too.
    func open(_ card: Card) {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let shell = scenes.compactMap { $0.keyWindow?.rootViewController as? Shell }.first
        shell?.open(card)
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
        view.backgroundColor = .clear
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
            content.button = .glass()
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
