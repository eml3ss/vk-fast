// SPDX-License-Identifier: GPL-3.0-only
import AVKit
import UIKit

/// The full player: the covers to turn by hand, the seek bar and glass
/// buttons over a blurred copy of the cover. Pulled down, it goes back into
/// the mini player (the system's zoom transition).
final class PlayerController: UIViewController {
    private let behind = Picture(side: 60, radius: 0)
    private let covers = CoverPager()
    private let name = UILabel()
    private let artist = UILabel()
    private let like = UIButton(configuration: .clearGlass())
    private let seek = UISlider()
    private let passed = UILabel()
    private let left = UILabel()
    private let back = UIButton(configuration: .clearGlass())
    private let play = PlayButton(points: 32)
    private let forward = UIButton(configuration: .clearGlass())
    private let shuffle = UIButton(configuration: .clearGlass())
    private let again = UIButton(configuration: .clearGlass())
    private let queue = UIButton(configuration: .clearGlass())
    private var ticking: CADisplayLink?
    private var seeking = false

    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }

    override func viewDidLoad() {
        super.viewDidLoad()
        overrideUserInterfaceStyle = .dark
        view.backgroundColor = .black
        build()
        NotificationCenter.default.addObserver(
            self, selector: #selector(showNow), name: .playbackChanged, object: nil)
        showNow()
    }

    // MARK: Layout

    private func build() {
        let blur = UIVisualEffectView(effect: UIBlurEffect(style: .systemThickMaterialDark))
        let shade = UIView()
        shade.backgroundColor = .black.withAlphaComponent(0.12)
        let close = round("chevron.down", 17, say("Закрыть", "Close")) { [weak self] in
            self?.dismiss(animated: true)
        }
        let route = Glass(style: .clear, interactive: true)
        let picker = AVRoutePickerView()
        picker.tintColor = .white
        picker.activeTintColor = Look.accent
        route.contentView.add(picker)
        picker.fill(route.contentView, inset: 4)

        name.font = .rounded(22, .bold, style: .title2)
        artist.font = .rounded(17, .regular, style: .body)
        artist.textColor = .white.withAlphaComponent(0.7)
        let text = UIStackView(arrangedSubviews: [name, artist])
        text.axis = .vertical
        text.spacing = 2
        setUp(like, "heart", 19, say("Нравится", "Like")) { [weak self] in
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            Store.shared.toggleLike(over: self)
        }

        seek.sliderStyle = .thumbless
        seek.minimumTrackTintColor = .white
        seek.maximumTrackTintColor = .white.withAlphaComponent(0.25)
        seek.accessibilityLabel = say("Перемотка", "Seek")
        seek.addAction(
            UIAction { [weak self] _ in
                guard let self else { return }
                self.showTimes(Double(self.seek.value))
                // VoiceOver moves the bar without touching it.
                self.seeking = self.seek.isTracking
                if !self.seeking { self.finishSeeking() }
            }, for: .valueChanged)
        seek.addAction(
            UIAction { [weak self] _ in
                if self?.seeking == true { self?.finishSeeking() }
            }, for: [.touchUpInside, .touchUpOutside, .touchCancel])
        for label in [passed, left] {
            label.font = .monospacedDigitSystemFont(ofSize: 12, weight: .medium)
            label.textColor = .white.withAlphaComponent(0.6)
        }

        setUp(back, "backward.fill", 24, say("Предыдущий трек", "Previous track")) {
            Store.shared.core.previous()
        }
        setUp(forward, "forward.fill", 24, say("Следующий трек", "Next track")) {
            Store.shared.core.next()
        }
        play.addAction(
            UIAction { _ in Store.shared.toggle() }, for: .primaryActionTriggered)
        setUp(shuffle, "shuffle", 16, say("Перемешать", "Shuffle")) {
            Store.shared.core.setShuffle(on: !Store.shared.now.shuffle)
        }
        setUp(again, "repeat", 16, say("Повтор", "Repeat")) {
            let order: [Repeat: Repeat] = [.off: .all, .all: .one, .one: .off]
            Store.shared.core.setRepeat(repeat: order[Store.shared.now.`repeat`] ?? .off)
        }
        setUp(queue, "list.bullet", 16, say("Очередь", "Queue")) { [weak self] in
            self?.openQueue()
        }
        covers.turned = { forward in
            let core = Store.shared.core
            forward ? core.next() : core.playBefore()
        }

        // Glass in one container melts together where it comes close.
        let transport = container([back, play, forward], spacing: 26)
        let tools = container([shuffle, again, route, queue], spacing: 14)
        view.add(behind, blur, shade, covers, close, text, like, seek, passed, left, transport, tools)
        for under in [behind, blur, shade] { under.fill(view) }
        let safe = view.safeAreaLayoutGuide
        let margin: CGFloat = 26
        // What is left over goes around the cover.
        let above = UILayoutGuide()
        let below = UILayoutGuide()
        view.addLayoutGuide(above)
        view.addLayoutGuide(below)
        let wide = covers.heightAnchor.constraint(
            equalTo: view.widthAnchor, constant: -2 * margin)
        wide.priority = .defaultHigh
        NSLayoutConstraint.activate([
            close.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 18),
            close.topAnchor.constraint(equalTo: safe.topAnchor, constant: 4),
            above.topAnchor.constraint(equalTo: close.bottomAnchor),
            above.bottomAnchor.constraint(equalTo: covers.topAnchor),
            above.heightAnchor.constraint(greaterThanOrEqualToConstant: 8),
            covers.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            covers.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            wide,
            covers.heightAnchor.constraint(
                lessThanOrEqualTo: view.widthAnchor, constant: -2 * margin),
            below.topAnchor.constraint(equalTo: covers.bottomAnchor),
            below.bottomAnchor.constraint(equalTo: text.topAnchor),
            below.heightAnchor.constraint(equalTo: above.heightAnchor),
            text.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: margin),
            text.trailingAnchor.constraint(equalTo: like.leadingAnchor, constant: -12),
            like.centerYAnchor.constraint(equalTo: text.centerYAnchor),
            like.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -margin),
            seek.topAnchor.constraint(equalTo: text.bottomAnchor, constant: 18),
            seek.leadingAnchor.constraint(equalTo: text.leadingAnchor),
            seek.trailingAnchor.constraint(equalTo: like.trailingAnchor),
            passed.topAnchor.constraint(equalTo: seek.bottomAnchor, constant: 2),
            passed.leadingAnchor.constraint(equalTo: seek.leadingAnchor),
            left.topAnchor.constraint(equalTo: passed.topAnchor),
            left.trailingAnchor.constraint(equalTo: seek.trailingAnchor),
            transport.topAnchor.constraint(equalTo: passed.bottomAnchor, constant: 16),
            transport.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            tools.topAnchor.constraint(equalTo: transport.bottomAnchor, constant: 22),
            tools.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            tools.bottomAnchor.constraint(equalTo: safe.bottomAnchor, constant: -10),
        ])
        for (control, side) in [
            (close as UIView, 44.0), (like, 46), (back, 64), (play, 84), (forward, 64), (shuffle, 48),
            (again, 48), (route, 48), (queue, 48),
        ] {
            control.widthAnchor.constraint(equalToConstant: side).isActive = true
            control.heightAnchor.constraint(equalToConstant: side).isActive = true
        }
    }

    private func container(_ views: [UIView], spacing: CGFloat) -> UIView {
        let effect = UIGlassContainerEffect()
        effect.spacing = 8
        let glass = UIVisualEffectView(effect: effect)
        let stack = UIStackView(arrangedSubviews: views)
        stack.alignment = .center
        stack.spacing = spacing
        glass.contentView.add(stack)
        stack.fill(glass.contentView)
        return glass
    }

    private func setUp(
        _ button: UIButton, _ symbol: String, _ points: CGFloat, _ label: String,
        _ act: @escaping () -> Void
    ) {
        button.configuration?.image = UIImage(systemName: symbol)
        button.configuration?.preferredSymbolConfigurationForImage = .init(
            pointSize: points, weight: .semibold)
        button.configuration?.cornerStyle = .capsule
        button.configuration?.contentInsets = .zero
        button.configuration?.baseForegroundColor = .white
        button.accessibilityLabel = label
        button.addAction(UIAction { _ in act() }, for: .primaryActionTriggered)
    }

    private func round(
        _ symbol: String, _ points: CGFloat, _ label: String, _ act: @escaping () -> Void
    ) -> UIButton {
        let button = UIButton(configuration: .clearGlass())
        setUp(button, symbol, points, label, act)
        return button
    }

    // MARK: State

    @objc private func showNow() {
        let now = Store.shared.now
        guard let song = now.song else {
            if presentingViewController != nil { dismiss(animated: true) }
            return
        }
        name.text = song.title
        artist.text = now.error ?? song.artist
        behind.show(song.coverUrl)
        let plays = now.status == .playing || now.status == .loading
        play.sign = now.status == .playing ? .pause : now.status == .loading ? .loading : .play
        like.configuration?.image = UIImage(systemName: song.liked ? "heart.fill" : "heart")
        like.configuration?.baseForegroundColor = song.liked ? .systemPink : .white
        shuffle.isHidden = now.endless
        again.isHidden = now.endless
        shuffle.configuration?.baseForegroundColor = now.shuffle ? Look.accent : .white
        again.configuration?.image = UIImage(
            systemName: now.`repeat` == .one ? "repeat.1" : "repeat")
        again.configuration?.baseForegroundColor = now.`repeat` == .off ? .white : Look.accent
        seek.maximumValue = Float(max(song.seconds, 1))
        covers.show(
            song, before: Store.shared.core.songBefore(),
            after: Store.shared.core.upcoming(limit: 1).first?.song, playing: plays)
        showPosition()
        tick(now.status == .playing)
    }

    private func finishSeeking() {
        seeking = false
        Store.shared.core.seek(position: Double(seek.value))
    }

    private func showPosition() {
        guard !seeking else { return }
        let position = Store.shared.core.now().position
        seek.value = Float(position)
        showTimes(position)
    }

    private func showTimes(_ position: Double) {
        let whole = Double(Store.shared.now.song?.seconds ?? 0)
        let texts = (Look.time(position), "−" + Look.time(whole - position))
        if passed.text != texts.0 { passed.text = texts.0 }
        if left.text != texts.1 { left.text = texts.1 }
    }

    /// The bar moves a few times a second, and only while it can be seen.
    private func tick(_ on: Bool) {
        let wanted = on && viewIfLoaded?.window != nil
        if wanted, ticking == nil {
            let link = CADisplayLink(target: Ticker(self), selector: #selector(Ticker.tick))
            link.preferredFrameRateRange = .init(minimum: 4, maximum: 10, preferred: 8)
            link.add(to: .main, forMode: .common)
            ticking = link
        } else if !wanted {
            ticking?.invalidate()
            ticking = nil
        }
    }

    /// A display link holds its target: this one lets the player go.
    private final class Ticker: NSObject {
        weak var player: PlayerController?
        init(_ player: PlayerController) { self.player = player }
        @MainActor @objc func tick() { player?.showPosition() }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        showNow()
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        tick(false)
    }

    private func openQueue() {
        let sheet = UINavigationController(rootViewController: QueueController())
        sheet.sheetPresentationController?.detents = [.medium(), .large()]
        sheet.sheetPresentationController?.prefersGrabberVisible = true
        present(sheet, animated: true)
    }
}

/// The playing track's cover between its neighbours, turned with a finger
/// either way. While paused it is smaller, and the neighbours show.
private final class CoverPager: UIView, UIGestureRecognizerDelegate {
    var turned: ((_ forward: Bool) -> Void)?

    private static let gap: CGFloat = 14
    private var pictures = (0..<3).map { _ in Picture(side: 400, radius: 22) }
    /// Under the covers: before, playing, after.
    private var songs: [Song?] = [nil, nil, nil]
    private var playing = true
    private var offset: CGFloat = 0
    private var busy = false
    private var waiting: (Song, Song?, Song?, Bool)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        pictures.forEach(addSubview)
        let pan = UIPanGestureRecognizer(target: self, action: #selector(panned))
        pan.delegate = self
        addGestureRecognizer(pan)
    }

    required init?(coder: NSCoder) { fatalError() }

    private var side: CGFloat { bounds.height * (playing ? 1 : 0.84) }

    override func layoutSubviews() {
        super.layoutSubviews()
        place()
    }

    private func place() {
        // Playing, the neighbours wait beyond the edges of the screen.
        let step = playing ? max(bounds.width, side) + Self.gap : side + Self.gap
        for (index, picture) in pictures.enumerated() {
            picture.bounds.size = CGSize(width: side, height: side)
            picture.center = CGPoint(
                x: bounds.midX + CGFloat(index - 1) * step + offset, y: bounds.midY)
        }
    }

    private var step: CGFloat { playing ? max(bounds.width, side) + Self.gap : side + Self.gap }

    func show(_ song: Song, before: Song?, after: Song?, playing now: Bool) {
        guard !busy else {
            waiting = (song, before, after, now)
            return
        }
        songs = [before, song, after]
        for (picture, song) in zip(pictures, songs) {
            picture.show(song?.coverUrl)
            picture.isHidden = song == nil
        }
        guard now != playing else { return }
        playing = now
        animate { self.place() }
    }

    private func animate(_ change: @escaping () -> Void, then: (() -> Void)? = nil) {
        UIView.animate(
            withDuration: 0.45, delay: 0, usingSpringWithDamping: 0.86, initialSpringVelocity: 0,
            options: [.allowUserInteraction, .beginFromCurrentState], animations: change,
            completion: { _ in then?() })
    }

    override func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard let pan = gesture as? UIPanGestureRecognizer else { return true }
        let speed = pan.velocity(in: self)
        return !busy && abs(speed.x) > abs(speed.y)
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        let moved = pan.translation(in: self).x
        let speed = pan.velocity(in: self).x
        let target = moved < 0 ? songs[2] : songs[0]
        switch pan.state {
        case .changed:
            // With nothing there the cover follows the finger reluctantly.
            offset = target == nil ? moved * 0.35 : moved
            place()
        case .ended:
            let far = abs(moved) > side * 0.28 || abs(speed) > 600
            guard target != nil, far, moved * speed >= 0 else { return settle() }
            turn(forward: moved < 0)
        case .cancelled, .failed: settle()
        default: break
        }
    }

    private func settle() {
        offset = 0
        animate { self.place() }
    }

    private func turn(forward: Bool) {
        busy = true
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        UIView.animate(
            withDuration: 0.28, delay: 0, options: [.curveEaseOut]
        ) {
            self.offset = forward ? -self.step : self.step
            self.place()
        } completion: { _ in
            // The cover that came takes the middle place as it is.
            if forward {
                self.pictures.append(self.pictures.removeFirst())
                self.pictures[2].isHidden = true
            } else {
                self.pictures.insert(self.pictures.removeLast(), at: 0)
                self.pictures[0].isHidden = true
            }
            self.offset = 0
            self.place()
            self.busy = false
            self.waiting = nil
            self.turned?(forward)
        }
    }
}

/// What plays next.
private final class QueueController: UITableViewController {
    private var coming: [Upcoming] = []

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Далее", "Up next")
        // The sheet's own glass is the ground.
        view.backgroundColor = .clear
        tableView.register(SongCell.self, forCellReuseIdentifier: "song")
        tableView.rowHeight = SongCell.height
        tableView.separatorStyle = .none
        NotificationCenter.default.addObserver(
            self, selector: #selector(showNow), name: .playbackChanged, object: nil)
        showNow()
    }

    @objc private func showNow() {
        let new = Store.shared.core.upcoming(limit: 200)
        guard new != coming || coming.isEmpty else { return }
        coming = new
        tableView.reloadData()
        var empty: UIContentUnavailableConfiguration?
        if coming.isEmpty {
            empty = .empty()
            empty?.text = say("Дальше пусто", "Nothing is next")
        }
        contentUnavailableConfiguration = empty
    }

    override func tableView(_ table: UITableView, numberOfRowsInSection: Int) -> Int { coming.count }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell = table.dequeueReusableCell(withIdentifier: "song", for: place) as! SongCell
        cell.show(coming[place.row].song, following: false)
        return cell
    }

    override func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        table.deselectRow(at: place, animated: true)
        Store.shared.core.jump(index: UInt32(place.row))
    }

    override func tableView(
        _ table: UITableView, trailingSwipeActionsConfigurationForRowAt place: IndexPath
    ) -> UISwipeActionsConfiguration? {
        guard let added = coming[place.row].added else { return nil }
        let remove = UIContextualAction(
            style: .destructive, title: say("Убрать", "Remove")
        ) { _, _, done in
            Store.shared.core.removeUpcoming(added: added)
            done(true)
        }
        return UISwipeActionsConfiguration(actions: [remove])
    }
}
