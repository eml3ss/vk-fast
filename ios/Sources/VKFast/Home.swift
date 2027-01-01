// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// VK's Home: the mix, the playlists made for the listener, mixes by artist,
/// genre and mood, friends' playlists and the editors' picks.
final class HomeController: UIViewController, UICollectionViewDelegate {
    private enum Section: Hashable {
        case mix, collections, artists, genres, moods, friends, editorial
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
    private var loaded = Date.distantPast
    private let glow = GlowView(strength: 0.3)
    private lazy var list = UICollectionView(frame: .zero, collectionViewLayout: layout())
    private lazy var items = source()

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Главная", "Home")
        navigationItem.largeTitleDisplayMode = .always
        navigationItem.rightBarButtonItem = accountButton()
        view.backgroundColor = .systemBackground
        list.backgroundColor = .clear
        list.delegate = self
        list.alwaysBounceVertical = true
        let refresh = UIRefreshControl()
        refresh.addAction(UIAction { [weak self] _ in self?.load() }, for: .valueChanged)
        list.refreshControl = refresh
        view.add(glow, list)
        list.fill(view)
        NSLayoutConstraint.activate([
            glow.topAnchor.constraint(equalTo: view.topAnchor),
            glow.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            glow.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            glow.heightAnchor.constraint(equalTo: view.heightAnchor, multiplier: 0.6),
        ])
        setContentScrollView(list)
        for name in [Notification.Name.playbackChanged] {
            NotificationCenter.default.addObserver(
                self, selector: #selector(showPlayback), name: name, object: nil)
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(comeBack),
            name: UIApplication.willEnterForegroundNotification, object: nil)
        fill()
        load()
    }

    private func accountButton() -> UIBarButtonItem {
        let button = UIBarButtonItem(
            image: UIImage(systemName: "person.crop.circle"), style: .plain, target: nil,
            action: nil)
        button.accessibilityLabel = say("Аккаунт", "Account")
        guard case .signedIn(let account) = Store.shared.account else { return button }
        button.menu = UIMenu(
            title: account.name,
            children: [
                UIAction(
                    title: say("Выйти", "Sign out"),
                    image: UIImage(systemName: "rectangle.portrait.and.arrow.right"),
                    attributes: .destructive
                ) { [weak self] _ in self?.askToSignOut() }
            ])
        return button
    }

    private func askToSignOut() {
        let alert = UIAlertController(
            title: say("Выйти из аккаунта?", "Sign out?"),
            message: say("Музыка остановится.", "The music will stop."), preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: say("Отмена", "Cancel"), style: .cancel))
        alert.addAction(
            UIAlertAction(title: say("Выйти", "Sign out"), style: .destructive) { _ in
                Store.shared.signOut()
            })
        present(alert, animated: true)
    }

    // MARK: Loading

    /// After a long while away VK has new playlists.
    @objc private func comeBack() {
        if Date().timeIntervalSince(loaded) > 3600 { load() }
    }

    private func load() {
        guard !loading else { return }
        loading = true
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
                self.home = home
                self.loaded = Date()
                self.fill()
            case .failure(let error):
                if case Failure.SignedOut = error {
                    Store.shared.report(error, over: self)
                } else if self.home == nil {
                    self.fill(problem: error.text)
                } else {
                    Store.shared.report(error, over: self)
                }
            }
        }
    }

    private func fill(problem: String? = nil) {
        var shown = NSDiffableDataSourceSnapshot<Section, Item>()
        shown.appendSections([.mix])
        shown.appendItems([.mix])
        func add(_ section: Section, _ items: [Item]) {
            guard !items.isEmpty else { return }
            shown.appendSections([section])
            // VK may send one card twice; here every item is one.
            var seen = Set<Item>()
            shown.appendItems(items.filter { seen.insert($0).inserted })
        }
        if let home {
            let recent = home.recent.map { [$0] } ?? []
            add(.collections, (recent + home.collections).map { .card(.collections, $0) })
            add(.artists, home.artistMixes.map { .artist($0) })
            add(.genres, home.genres.map { .tile($0) })
            add(.moods, home.moods.map { .tile($0) })
            add(.friends, home.friends.map { .friend($0) })
            add(.editorial, home.editorial.map { .card(.editorial, $0) })
        }
        items.apply(shown, animatingDifferences: false)
        showState(problem)
        showPlayback()
    }

    private lazy var state = StateView { [weak self] in
        self?.fill()
        self?.load()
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
                state.centerYAnchor.constraint(equalTo: view.centerYAnchor, constant: 150),
                state.widthAnchor.constraint(equalTo: view.widthAnchor, constant: -64),
            ])
        }
        state.show(problem)
    }

    // MARK: Cells

    private func source() -> UICollectionViewDiffableDataSource<Section, Item> {
        let mix = UICollectionView.CellRegistration<MixCell, Void> { [weak self] cell, _, _ in
            cell.play = { Store.shared.play(.own, over: self) }
        }
        let card = UICollectionView.CellRegistration<CoverCell, Card> { [weak self] cell, _, card in
            cell.show(card) { Store.shared.play(.page(card.id), over: self) }
        }
        let friend = UICollectionView.CellRegistration<CoverCell, FriendCard> {
            [weak self] cell, _, friend in
            cell.show(friend.card, friend: friend) {
                Store.shared.play(.page(friend.card.id), over: self)
            }
        }
        let artist = UICollectionView.CellRegistration<ArtistCell, ArtistTile> { cell, _, tile in
            cell.show(tile)
        }
        let tile = UICollectionView.CellRegistration<TileCell, Tile> { cell, _, tile in
            cell.show(tile)
        }
        let source = UICollectionViewDiffableDataSource<Section, Item>(collectionView: list) {
            list, place, item in
            switch item {
            case .mix:
                list.dequeueConfiguredReusableCell(using: mix, for: place, item: ())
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
        let header = UICollectionView.SupplementaryRegistration<UICollectionViewListCell>(
            elementKind: UICollectionView.elementKindSectionHeader
        ) { [weak self] cell, _, place in
            guard let self, let section = self.items.sectionIdentifier(for: place.section) else {
                return
            }
            var content = UIListContentConfiguration.extraProminentInsetGroupedHeader()
            content.text = self.name(of: section)
            content.textProperties.font = .rounded(21, .bold, style: .title3)
            content.textProperties.color = .label
            content.directionalLayoutMargins = .init(top: 10, leading: 0, bottom: 8, trailing: 0)
            cell.contentConfiguration = content
            cell.backgroundConfiguration = .clear()
        }
        source.supplementaryViewProvider = { list, _, place in
            list.dequeueConfiguredReusableSupplementary(using: header, for: place)
        }
        return source
    }

    private func name(of section: Section) -> String {
        switch section {
        case .mix: ""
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
        let settings = UICollectionViewCompositionalLayoutConfiguration()
        settings.interSectionSpacing = 14
        return UICollectionViewCompositionalLayout(
            sectionProvider: { [weak self] index, _ in
                guard let self, let section = self.items.sectionIdentifier(for: index) else {
                    return nil
                }
                switch section {
                case .mix:
                    return Self.row(
                        width: .fractionalWidth(1), height: .absolute(210), scrolls: false)
                case .collections, .editorial, .friends:
                    return Self.row(width: .absolute(158), height: .estimated(206))
                case .artists:
                    return Self.row(width: .absolute(236), height: .absolute(150))
                case .genres, .moods:
                    return Self.row(width: .absolute(172), height: .absolute(84), rows: 2)
                }
            }, configuration: settings)
    }

    private static func row(
        width: NSCollectionLayoutDimension, height: NSCollectionLayoutDimension,
        rows: Int = 1, scrolls: Bool = true
    ) -> NSCollectionLayoutSection {
        let item = NSCollectionLayoutItem(
            layoutSize: .init(widthDimension: .fractionalWidth(1), heightDimension: height))
        let group = NSCollectionLayoutGroup.vertical(
            layoutSize: .init(
                widthDimension: width,
                heightDimension: rows > 1
                    ? .absolute(height.dimension * CGFloat(rows) + 12 * CGFloat(rows - 1)) : height),
            subitems: Array(repeating: item, count: rows))
        group.interItemSpacing = .fixed(12)
        let section = NSCollectionLayoutSection(group: group)
        section.interGroupSpacing = 12
        section.contentInsets = .init(
            top: 0, leading: Look.margin, bottom: 0, trailing: Look.margin)
        if scrolls {
            section.orthogonalScrollingBehavior = .continuous
            section.boundarySupplementaryItems = [
                .init(
                    layoutSize: .init(
                        widthDimension: .fractionalWidth(1), heightDimension: .estimated(44)),
                    elementKind: UICollectionView.elementKindSectionHeader, alignment: .top)
            ]
        }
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
        case .card(_, let card): open(card, from: place)
        case .friend(let friend): open(friend.card, from: place)
        case .artist(let tile): Store.shared.play(.mix(tile.id), over: self)
        case .tile(let tile): Store.shared.play(.mix(tile.id), over: self)
        case nil: break
        }
    }

    private func open(_ card: Card, from place: IndexPath) {
        let page = PageController(card: card)
        // The cover grows into the page, and goes back into its place.
        page.preferredTransition = .zoom { [weak self] _ in
            (self?.list.cellForItem(at: place) as? CoverCell)?.cover
        }
        navigationController?.pushViewController(page, animated: true)
    }
}

/// A wheel, or what went wrong with a button to try again.
final class StateView: UIStackView {
    private let wheel = UIActivityIndicatorView(style: .medium)
    private let text = UILabel()
    private let again = UIButton(configuration: .glass())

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
}

/// A cell with a sign of what plays.
@MainActor
protocol PlaybackCell {
    func showPlayback()
}

/// The listener's own mix, over moving colours.
private final class MixCell: UICollectionViewCell, PlaybackCell {
    private let glow = GlowView(strength: 0.95)
    private let button = PlayButton(points: 26)
    var play: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.backgroundColor = UIColor(red: 0.1, green: 0.16, blue: 0.42, alpha: 1)
        contentView.clipsToBounds = true
        contentView.cornerConfiguration = .corners(radius: 30)
        contentView.overrideUserInterfaceStyle = .dark
        let name = UILabel()
        name.text = say("VK Микс", "VK Mix")
        name.font = .rounded(30, .bold, style: .title1)
        name.textColor = .white
        let about = UILabel()
        about.text = say("Музыка под ваш вкус, без конца", "Endless music to your taste")
        about.font = .preferredFont(forTextStyle: .subheadline)
        about.textColor = .white.withAlphaComponent(0.8)
        about.numberOfLines = 2
        let text = UIStackView(arrangedSubviews: [name, about])
        text.axis = .vertical
        text.spacing = 2
        contentView.add(glow, text, button)
        glow.fill(contentView)
        button.addAction(UIAction { [weak self] _ in self?.play?() }, for: .primaryActionTriggered)
        NSLayoutConstraint.activate([
            text.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 22),
            text.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -20),
            text.trailingAnchor.constraint(equalTo: button.leadingAnchor, constant: -12),
            button.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),
            button.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -20),
            button.widthAnchor.constraint(equalToConstant: 68),
            button.heightAnchor.constraint(equalToConstant: 68),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func showPlayback() {
        button.follow(Source.own.id)
        glow.moves = button.sign == .pause
    }
}

/// A playlist: its cover with a glass button, and its name.
final class CoverCell: UICollectionViewCell, PlaybackCell {
    let cover = Picture(side: 158, radius: 16)
    private let name = UILabel()
    private let about = UILabel()
    private let button = PlayButton(points: 15)
    private let badge = Glass(style: .clear)
    private let matches = UILabel()
    private let friend = Picture(side: 26, radius: 13)
    private var id = ""
    private var play: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(14.5, .semibold, style: .subheadline)
        name.numberOfLines = 1
        about.font = .rounded(12.5, .regular, style: .footnote)
        about.textColor = .secondaryLabel
        about.numberOfLines = 1
        matches.font = .rounded(12.5, .semibold, style: .footnote)
        matches.textColor = .white
        let match = UIStackView(arrangedSubviews: [friend, matches])
        match.spacing = 6
        match.alignment = .center
        badge.contentView.add(match)
        contentView.add(cover, name, about, button, badge)
        button.addAction(UIAction { [weak self] _ in self?.play?() }, for: .primaryActionTriggered)
        NSLayoutConstraint.activate([
            cover.topAnchor.constraint(equalTo: contentView.topAnchor),
            cover.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            cover.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            cover.heightAnchor.constraint(equalTo: cover.widthAnchor),
            button.trailingAnchor.constraint(equalTo: cover.trailingAnchor, constant: -8),
            button.bottomAnchor.constraint(equalTo: cover.bottomAnchor, constant: -8),
            button.widthAnchor.constraint(equalToConstant: 42),
            button.heightAnchor.constraint(equalToConstant: 42),
            badge.leadingAnchor.constraint(equalTo: cover.leadingAnchor, constant: 8),
            badge.topAnchor.constraint(equalTo: cover.topAnchor, constant: 8),
            match.leadingAnchor.constraint(equalTo: badge.contentView.leadingAnchor, constant: 3),
            match.trailingAnchor.constraint(
                equalTo: badge.contentView.trailingAnchor, constant: -10),
            match.topAnchor.constraint(equalTo: badge.contentView.topAnchor, constant: 3),
            match.bottomAnchor.constraint(equalTo: badge.contentView.bottomAnchor, constant: -3),
            friend.widthAnchor.constraint(equalToConstant: 26),
            friend.heightAnchor.constraint(equalToConstant: 26),
            name.topAnchor.constraint(equalTo: cover.bottomAnchor, constant: 8),
            name.leadingAnchor.constraint(equalTo: cover.leadingAnchor, constant: 2),
            name.trailingAnchor.constraint(equalTo: cover.trailingAnchor),
            about.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 1),
            about.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            about.trailingAnchor.constraint(equalTo: name.trailingAnchor),
            about.bottomAnchor.constraint(
                lessThanOrEqualTo: contentView.bottomAnchor, constant: -2),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ card: Card, friend shown: FriendCard? = nil, play: @escaping () -> Void) {
        id = card.id
        self.play = play
        cover.show(card.coverUrl)
        name.text = card.title
        about.text = card.subtitle
        badge.isHidden = shown?.matches == nil
        matches.text = shown?.matches
        friend.show(shown?.friendPhoto)
        showPlayback()
    }

    func showPlayback() { button.follow(id) }
}

/// A mix by an artist: the photo with a strip of glass over its foot.
private final class ArtistCell: UICollectionViewCell, PlaybackCell {
    private let photo = Picture(side: 236, radius: 24)
    private let strip = Glass(style: .clear)
    private let name = UILabel()
    private let sign = UIImageView()
    private var id = ""

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(15, .semibold, style: .subheadline)
        name.textColor = .white
        sign.tintColor = .white
        sign.contentMode = .center
        sign.preferredSymbolConfiguration = .init(pointSize: 14, weight: .semibold)
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        contentView.add(photo, strip)
        photo.fill(contentView)
        strip.overrideUserInterfaceStyle = .dark
        strip.contentView.add(name, sign)
        NSLayoutConstraint.activate([
            strip.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 8),
            strip.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -8),
            strip.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -8),
            strip.heightAnchor.constraint(equalToConstant: 42),
            name.leadingAnchor.constraint(equalTo: strip.contentView.leadingAnchor, constant: 16),
            name.centerYAnchor.constraint(equalTo: strip.contentView.centerYAnchor),
            name.trailingAnchor.constraint(lessThanOrEqualTo: sign.leadingAnchor, constant: -8),
            sign.trailingAnchor.constraint(
                equalTo: strip.contentView.trailingAnchor, constant: -14),
            sign.centerYAnchor.constraint(equalTo: strip.contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ tile: ArtistTile) {
        id = tile.id
        name.text = tile.title
        photo.show(tile.photoUrl)
        showPlayback()
    }

    func showPlayback() { sign.follow(id) }
}

/// A genre or a mood over VK's own picture.
private final class TileCell: UICollectionViewCell, PlaybackCell {
    private let picture = Picture(side: 172, radius: 18)
    private let name = UILabel()
    private let plate = Glass(style: .clear)
    private let sign = UIImageView()
    private var id = ""

    override init(frame: CGRect) {
        super.init(frame: frame)
        name.font = .rounded(15, .bold, style: .subheadline)
        name.textColor = .white
        name.numberOfLines = 2
        name.layer.shadowOpacity = 0.35
        name.layer.shadowRadius = 4
        name.layer.shadowOffset = .zero
        sign.tintColor = .white
        sign.contentMode = .center
        sign.preferredSymbolConfiguration = .init(pointSize: 12, weight: .semibold)
        contentView.add(picture, name, plate)
        picture.fill(contentView)
        plate.overrideUserInterfaceStyle = .dark
        plate.contentView.add(sign)
        sign.fill(plate.contentView)
        NSLayoutConstraint.activate([
            name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 12),
            name.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 10),
            name.trailingAnchor.constraint(
                lessThanOrEqualTo: contentView.trailingAnchor, constant: -44),
            plate.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 10),
            plate.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -9),
            plate.widthAnchor.constraint(equalToConstant: 28),
            plate.heightAnchor.constraint(equalToConstant: 28),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ tile: Tile) {
        id = tile.id
        name.text = tile.title
        picture.show(tile.imageUrl)
        showPlayback()
    }

    func showPlayback() {
        sign.follow(id)
        plate.isHidden = Store.shared.now.from != id && Store.shared.starting != id
    }
}

extension UIImageView {
    /// The sign of a card that plays as a whole.
    @MainActor
    fileprivate func follow(_ id: String) {
        let store = Store.shared
        let waits = store.starting == id
        let plays =
            store.starting == nil && store.now.from == id
            && (store.now.status == .playing || store.now.status == .loading)
        image = UIImage(
            systemName: waits ? "ellipsis" : plays ? "waveform" : "play.fill")
        removeAllSymbolEffects()
        if waits || plays { addSymbolEffect(.variableColor.iterative, options: .repeating) }
    }
}
