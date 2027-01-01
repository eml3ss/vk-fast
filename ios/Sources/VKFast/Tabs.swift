// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// The pages under the system's glass bar, with the mini player over it and the
/// search apart at its right.
final class MainTabs: UITabBarController {
    static let library = "library"

    let mini = MiniPlayer()
    private let searching = SearchController()
    private lazy var found = UINavigationController(rootViewController: searching)
    private lazy var searchTab = UISearchTab { [weak self] _ in
        self?.found ?? UIViewController()
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        tabBarMinimizeBehavior = .onScrollDown
        // One tap to type; closing the search leads back to the tab before.
        searchTab.automaticallyActivatesSearch = true
        searching.appeared = { [weak self] in
            self?.searchTab.automaticallyActivatesSearch = true
        }
        tabs = [
            UITab(
                title: say("Главная", "Home"), image: UIImage(systemName: "house.fill"),
                identifier: "home"
            ) { _ in UINavigationController(rootViewController: HomeController()) },
            UITab(
                title: say("Библиотека", "Library"),
                image: UIImage(systemName: "square.stack.fill"), identifier: Self.library
            ) { _ in
                UINavigationController(rootViewController: LibraryController(style: .plain))
            },
            searchTab,
        ]
        // There with nothing to play too: the bar stands the same.
        bottomAccessory = UITabAccessory(contentView: mini)
        NotificationCenter.default.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        showPlayback()
    }

    @objc private func showPlayback() { mini.show(Store.shared.now) }

    /// Opens the search with the words in its field and no keyboard.
    func search(for text: String) {
        found.popToRootViewController(animated: false)
        if selectedTab !== searchTab {
            // Until it is there: typing is not what it opens for now.
            searchTab.automaticallyActivatesSearch = false
            selectedTab = searchTab
        }
        searching.loadViewIfNeeded()
        searching.look(for: text, remember: false)
    }
}

/// The playing track in the tab bar. A tap or a swipe up opens the player, a
/// swipe aside turns the track.
final class MiniPlayer: UIView, UIGestureRecognizerDelegate {
    var open: (() -> Void)?
    /// A finger takes the player up out of it.
    var pulled: ((Pull) -> Void)?
    var coverPlace: CGRect { cover.convert(cover.bounds, to: self) }

    private let moving = UIView()
    private let cover = Picture(side: 34, radius: 8)
    private let name = UILabel()
    private let artist = UILabel()
    private let button = UIButton(configuration: .plain())
    private let forward = UIButton(configuration: .plain())
    private let line = UIView()
    private var played: NSLayoutConstraint?
    private var link: Timer?
    private var shown: String?
    private let pan = UIPanGestureRecognizer()

    override init(frame: CGRect) {
        super.init(frame: frame)
        clipsToBounds = true
        cornerConfiguration = .capsule()
        name.font = .systemFont(ofSize: 14, weight: .semibold)
        artist.font = .systemFont(ofSize: 12)
        artist.textColor = .secondaryLabel
        for control in [button, forward] {
            control.configuration?.baseForegroundColor = .label
            control.configuration?.contentInsets = .zero
            control.configuration?.preferredSymbolConfigurationForImage = .init(
                pointSize: 18, weight: .semibold)
        }
        forward.configuration?.image = UIImage(systemName: "forward.fill")
        forward.accessibilityLabel = say("Следующий трек", "Next track")
        button.addAction(
            UIAction { _ in
                buzz(.medium)
                Store.shared.toggle()
            }, for: .primaryActionTriggered)
        forward.addAction(
            UIAction { [weak self] _ in self?.turn(forward: true) }, for: .primaryActionTriggered)
        let text = UIStackView(arrangedSubviews: [name, artist])
        text.axis = .vertical
        moving.add(cover, text)
        line.backgroundColor = Look.accent
        let buttons = UIStackView(arrangedSubviews: [button, forward])
        add(moving, buttons, line)
        // The bar gives the view its size later: until then it has none.
        let room = moving.trailingAnchor.constraint(equalTo: buttons.leadingAnchor)
        let end = text.trailingAnchor.constraint(equalTo: moving.trailingAnchor, constant: -6)
        for late in [room, end] { late.priority = .init(999) }
        let width = line.widthAnchor.constraint(equalToConstant: 0)
        played = width
        NSLayoutConstraint.activate([
            moving.leadingAnchor.constraint(equalTo: leadingAnchor),
            moving.topAnchor.constraint(equalTo: topAnchor),
            moving.bottomAnchor.constraint(equalTo: bottomAnchor),
            room, end,
            cover.leadingAnchor.constraint(equalTo: moving.leadingAnchor, constant: 12),
            cover.centerYAnchor.constraint(equalTo: moving.centerYAnchor),
            cover.widthAnchor.constraint(equalToConstant: 34),
            cover.heightAnchor.constraint(equalToConstant: 34),
            text.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 10),
            text.centerYAnchor.constraint(equalTo: moving.centerYAnchor),
            button.widthAnchor.constraint(equalToConstant: 44),
            forward.widthAnchor.constraint(equalToConstant: 44),
            buttons.topAnchor.constraint(equalTo: topAnchor),
            buttons.bottomAnchor.constraint(equalTo: bottomAnchor),
            buttons.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
            line.leadingAnchor.constraint(equalTo: leadingAnchor),
            line.bottomAnchor.constraint(equalTo: bottomAnchor),
            line.heightAnchor.constraint(equalToConstant: 2),
            width,
        ])
        addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tapped)))
        pan.addTarget(self, action: #selector(panned))
        pan.delegate = self
        addGestureRecognizer(pan)
        registerForTraitChanges([UITraitTabAccessoryEnvironment.self]) { (mini: MiniPlayer, _) in
            mini.setNeedsLayout()
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ now: Now) {
        for control in [button, forward] { control.isEnabled = now.song != nil }
        guard let song = now.song else {
            shown = nil
            cover.show(nil)
            name.text = say("Не воспроизводится", "Not playing")
            name.textColor = .secondaryLabel
            artist.text = nil
            artist.isHidden = true
            button.configuration?.image = UIImage(systemName: "play.fill")
            showPosition()
            follow(false)
            return
        }
        name.textColor = .label
        artist.isHidden = false
        // The old track is on its way out: the new one comes after it.
        if !turning {
            let fill = {
                self.cover.show(song.coverUrl)
                self.name.text = song.title
                self.artist.text = now.error ?? song.artist
            }
            if let shown, shown != song.id, window != nil {
                UIView.transition(
                    with: moving, duration: 0.3,
                    options: [.transitionCrossDissolve, .allowUserInteraction], animations: fill)
            } else {
                fill()
            }
            shown = song.id
        }
        let plays = now.status == .playing || now.status == .loading
        button.configuration?.image = UIImage(systemName: plays ? "pause.fill" : "play.fill")
        button.accessibilityLabel = plays ? say("Пауза", "Pause") : say("Слушать", "Play")
        showPosition()
        follow(now.status == .playing)
    }

    /// The line moves once a second, and not at all while paused or unseen.
    private func follow(_ plays: Bool) {
        link?.invalidate()
        link = nil
        guard plays, window != nil else { return }
        let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.showPosition() }
        }
        timer.tolerance = 0.2
        RunLoop.main.add(timer, forMode: .common)
        link = timer
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        follow(Store.shared.now.status == .playing)
    }

    private func showPosition() {
        let now = Store.shared.core.now()
        let whole = Double(now.song?.seconds ?? 0)
        let part = whole > 0 ? (now.position / whole).clamped(0...1) : 0
        played?.constant = bounds.width * part
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let small = traitCollection.tabAccessoryEnvironment == .inline
        if forward.isHidden != small { forward.isHidden = small }
    }

    @objc private func tapped() { open?() }

    /// Asked about the gestures of the bar around it too.
    override func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard gesture === pan else { return true }
        guard Store.shared.now.song != nil else { return false }
        let way = pan.way(in: self)
        return abs(way.dx) > abs(way.dy) || way.dy < 0
    }

    private var aside = false
    private var turning = false

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        let moved = pan.translation(in: self)
        let speed = pan.velocity(in: self)
        switch pan.state {
        case .began:
            let way = pan.way(in: self)
            aside = abs(way.dx) > abs(way.dy)
            if !aside { pulled?(Pull(pan)) }
        case .changed where aside:
            FullRate.shared.hold(for: 0.3)
            moving.transform = .init(translationX: moved.x, y: 0)
            moving.alpha = 1 - (abs(moved.x) / bounds.width).clamped(0...0.8)
        case .ended where aside:
            let far = abs(moved.x) > bounds.width * 0.28 || abs(speed.x) > 600
            let sameWay = moved.x * speed.x >= 0
            far && sameWay ? turn(forward: moved.x < 0) : settle()
        case .cancelled where aside: settle()
        default: if !aside { pulled?(Pull(pan)) }
        }
    }

    private func settle() {
        FullRate.shared.hold(for: 0.6)
        UIView.animate(
            withDuration: 0.45, delay: 0, usingSpringWithDamping: 0.9, initialSpringVelocity: 0,
            options: [.allowUserInteraction]
        ) {
            self.moving.transform = .identity
            self.moving.alpha = 1
        }
    }

    private func turn(forward: Bool) {
        let core = Store.shared.core
        // Pressed again while one is leaving: that one is enough to see.
        guard !turning else { return forward ? core.next() : core.playBefore() }
        turning = true
        let way: CGFloat = forward ? -1 : 1
        buzz(.medium)
        FullRate.shared.hold(for: 0.6)
        UIView.animate(withDuration: 0.16, delay: 0, options: [.curveEaseIn]) {
            self.moving.transform = .init(translationX: way * self.bounds.width * 0.6, y: 0)
            self.moving.alpha = 0
        } completion: { _ in
            self.turning = false
            self.shown = nil
            self.show(core.now())
            self.moving.transform = .init(translationX: -way * self.bounds.width * 0.4, y: 0)
            self.settle()
        }
        DispatchQueue.main.async { forward ? core.next() : core.playBefore() }
    }
}
