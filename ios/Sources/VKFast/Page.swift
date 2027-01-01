// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// A playlist or an album.
final class PageController: UITableViewController {
    private let card: Card
    private var songs: [Song] = []
    private let header: PageHeader

    init(card: Card) {
        self.card = card
        header = PageHeader(card: card)
        super.init(style: .plain)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        navigationItem.largeTitleDisplayMode = .never
        view.backgroundColor = .systemBackground
        tableView.register(SongCell.self, forCellReuseIdentifier: "song")
        tableView.rowHeight = SongCell.height
        tableView.separatorInset = .init(top: 0, left: Look.margin + 62, bottom: 0, right: 0)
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
        tableView.tableHeaderView = header
        tableView.tableFooterView = UIView()
        NotificationCenter.default.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        load()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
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

    private func load() {
        tableView.tableFooterView = UIView()
        header.wheel.startAnimating()
        Task { [weak self, id = card.id] in
            do {
                let page = try await Store.shared.core.openPage(id: id)
                guard let self else { return }
                self.songs = page.songs
                self.header.show(page)
                self.tableView.reloadData()
                self.view.setNeedsLayout()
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
        cell.show(songs[place.row])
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

/// The cover over a blurred copy of itself, the names and the buttons.
private final class PageHeader: UIView {
    let play = UIButton(configuration: .prominentGlass())
    let shuffle = UIButton(configuration: .glass())
    let wheel = UIActivityIndicatorView(style: .medium)
    private let cover = Picture(side: 220, radius: 18)
    private let behind = Picture(side: 60, radius: 0)
    private let name = UILabel()
    private let about = UILabel()

    init(card: Card) {
        super.init(frame: CGRect(x: 0, y: 0, width: 390, height: 420))
        name.font = .rounded(20, .bold, style: .title3)
        about.font = .rounded(15, .regular, style: .subheadline)
        about.textColor = .secondaryLabel
        for label in [name, about] {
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
        let blur = UIVisualEffectView(effect: UIBlurEffect(style: .systemThinMaterial))
        let fade = FadeView()
        let buttons = UIStackView(arrangedSubviews: [play, shuffle])
        buttons.distribution = .fillEqually
        buttons.spacing = 10
        add(behind, blur, fade, cover, name, about, buttons, wheel)
        let width = cover.widthAnchor.constraint(equalTo: widthAnchor, multiplier: 0.52)
        width.priority = .defaultHigh
        let foot = buttons.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -14)
        foot.priority = .defaultHigh
        NSLayoutConstraint.activate([
            // Goes on above the list, under the glass of the bar.
            behind.topAnchor.constraint(equalTo: topAnchor, constant: -400),
            behind.leadingAnchor.constraint(equalTo: leadingAnchor),
            behind.trailingAnchor.constraint(equalTo: trailingAnchor),
            behind.bottomAnchor.constraint(equalTo: bottomAnchor),
            fade.topAnchor.constraint(equalTo: topAnchor),
            fade.leadingAnchor.constraint(equalTo: leadingAnchor),
            fade.trailingAnchor.constraint(equalTo: trailingAnchor),
            fade.bottomAnchor.constraint(equalTo: bottomAnchor),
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
            buttons.topAnchor.constraint(equalTo: about.bottomAnchor, constant: 14),
            buttons.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            buttons.trailingAnchor.constraint(equalTo: name.trailingAnchor),
            buttons.heightAnchor.constraint(equalToConstant: 44),
            foot,
            wheel.centerXAnchor.constraint(equalTo: centerXAnchor),
            wheel.topAnchor.constraint(equalTo: bottomAnchor, constant: 30),
        ])
        blur.fill(behind)
        show(title: card.title, about: card.subtitle, cover: card.coverUrl)
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ page: Page) {
        show(title: page.title, about: page.subtitle, cover: page.coverUrl)
    }

    private func show(title: String, about text: String, cover address: String?) {
        name.text = title
        about.text = text
        if let address {
            cover.show(address)
            behind.show(address)
        }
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

/// From nothing to the page's own colour.
private final class FadeView: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        paint()
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (view: FadeView, _) in
            view.paint()
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    private func paint() {
        let ground = UIColor.systemBackground.resolvedColor(with: traitCollection)
        (layer as? CAGradientLayer)?.colors = [
            ground.withAlphaComponent(0).cgColor, ground.cgColor,
        ]
    }
}

/// A track in a list.
final class SongCell: UITableViewCell {
    static let height: CGFloat = 59

    private let cover = Picture(side: 50, radius: 7)
    private let veil = UIView()
    private let sign = UIImageView(image: UIImage(systemName: "waveform"))
    private let name = UILabel()
    private let artist = UILabel()
    private let time = UILabel()
    private let explicit = UIImageView(image: UIImage(systemName: "e.square.fill"))
    private var id = ""

    override init(style: CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundColor = .clear
        name.font = .rounded(15.5, .regular, style: .body)
        artist.font = .rounded(12.75, .regular, style: .footnote)
        artist.textColor = .secondaryLabel
        time.font = .monospacedDigitSystemFont(ofSize: 12.75, weight: .regular)
        time.textColor = .secondaryLabel
        explicit.tintColor = .tertiaryLabel
        explicit.preferredSymbolConfiguration = .init(pointSize: 11)
        veil.backgroundColor = .black.withAlphaComponent(0.45)
        sign.tintColor = .white
        sign.contentMode = .center
        let second = UIStackView(arrangedSubviews: [explicit, artist])
        second.spacing = 4
        second.alignment = .center
        for view in [time, explicit] {
            view.setContentCompressionResistancePriority(.required, for: .horizontal)
            view.setContentHuggingPriority(.required, for: .horizontal)
        }
        cover.add(veil)
        veil.fill(cover)
        veil.add(sign)
        sign.fill(veil)
        contentView.add(cover, name, second, time)
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(
                equalTo: contentView.leadingAnchor, constant: Look.margin),
            cover.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            cover.widthAnchor.constraint(equalToConstant: 50),
            cover.heightAnchor.constraint(equalToConstant: 50),
            name.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 12),
            name.bottomAnchor.constraint(equalTo: contentView.centerYAnchor, constant: 1),
            name.trailingAnchor.constraint(
                lessThanOrEqualTo: time.leadingAnchor, constant: -10),
            second.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            second.topAnchor.constraint(equalTo: contentView.centerYAnchor, constant: 3),
            second.trailingAnchor.constraint(
                lessThanOrEqualTo: time.leadingAnchor, constant: -10),
            time.trailingAnchor.constraint(
                equalTo: contentView.trailingAnchor, constant: -Look.margin),
            time.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ song: Song, following: Bool = true) {
        id = following ? song.id : ""
        cover.show(song.coverUrl)
        name.text = song.title
        artist.text = song.artist
        time.text = Look.time(Double(song.seconds))
        explicit.isHidden = !song.explicit
        contentView.alpha = song.unavailable ? 0.4 : 1
        showPlayback()
    }

    func showPlayback() {
        let now = Store.shared.now
        let current = !id.isEmpty && now.song?.id == id
        name.textColor = current ? Look.accent : .label
        veil.isHidden = !current
        sign.removeAllSymbolEffects()
        if current, now.status == .playing {
            sign.addSymbolEffect(.variableColor.iterative, options: .repeating)
        }
    }
}
