// SPDX-License-Identifier: GPL-3.0-only
import AVKit
import UIKit

/// The full player: the covers to turn by hand, the seek bar and the buttons
/// over a blurred copy of the cover. Glass is for the few that stand apart. `Shell` opens and closes it.
final class PlayerController: UIViewController {
    var close: (() -> Void)?
    var pulled: ((Pull) -> Void)?
    /// The screen's own: those of the view change while it is on its way.
    var insets = UIEdgeInsets.zero {
        didSet {
            guard insets != oldValue else { return }
            for (edge, inset) in zip(
                edges, [insets.top, insets.left, -insets.bottom, -insets.right])
            { edge.constant = inset }
        }
    }
    /// The ground over everything, from 0 to 1. Glass that fades itself
    /// would stop being glass.
    var curtain: CGFloat = 0 { didSet { front.alpha = curtain } }
    /// Of the cover that is shown: the large one, or the small one over the
    /// queue.
    var coversAlpha: CGFloat = 1 {
        didSet { side != nil ? (small.alpha = coversAlpha) : (covers.alpha = coversAlpha) }
    }
    /// The playing cover, in the view.
    var coverPlace: CGRect { side != nil ? head.layoutFrame : largePlace }
    var coverRadius: CGFloat { side != nil ? Self.smallRadius : CoverPager.radius }

    private let ground = LiveGround()
    private let front = UIView()
    private let frontPicture = Picture(softly: 60)
    private var edges: [NSLayoutConstraint] = []
    private let covers = CoverPager()
    private let name = UILabel()
    private let artist = UILabel()
    private let explicit = UIImageView(image: UIImage(systemName: "e.square"))
    /// The artist's name leads to a page.
    private let way = UIImageView(image: UIImage(systemName: "chevron.right"))
    private lazy var titleRow = WayRow([name, explicit], spacing: 7) { [weak self] in
        guard let menu = Store.shared.core.songActions(place: .playing) else { return }
        buzz(.light)
        Store.shared.openAlbum(of: menu, over: self)
    }
    private lazy var artistRow = WayRow([artist, way], spacing: 5) { [weak self] in
        guard let menu = Store.shared.core.songActions(place: .playing) else { return }
        buzz(.light)
        Store.shared.open(oneOf: menu.artists, over: self)
    }
    /// What it plays from.
    private let source = UILabel()
    private let sourceName = UILabel()
    private let more = UIButton(configuration: .clearGlass())
    private let like = UIButton(configuration: .plain())
    private let seek = UISlider()
    private let passed = UILabel()
    private let left = UILabel()
    private let quality = QualityMark()
    private let back = UIButton(configuration: .plain())
    private let play = PlayButton(points: 32)
    private let forward = UIButton(configuration: .plain())
    private let shuffle = UIButton(configuration: .plain())
    private let again = UIButton(configuration: .plain())
    private let queue = UIButton(configuration: .plain())
    private let lyrics = UIButton(configuration: .plain())
    private static let smallSide: CGFloat = 64
    private static let smallRadius: CGFloat = 10
    /// The queue takes the place of the large cover, which flies up into a
    /// small one, and the names go with it.
    private let pane = QueuePane()
    private let small = Picture(side: CoverPager.cover, radius: CoverPager.radius)
    /// The small cover's place.
    private let head = UILayoutGuide()
    private let words = LyricsPane()
    private enum Side { case queue, lyrics }
    /// What is open in place of the large cover.
    private var side: Side?
    private var underCover: [NSLayoutConstraint] = []
    private var besideCover: [NSLayoutConstraint] = []
    private var switching: UIViewPropertyAnimator?
    private var largePlace: CGRect { covers.convert(covers.coverPlace, to: view) }
    private var ticking: CADisplayLink?
    private var seeking = false
    private let pull = UIPanGestureRecognizer()
    private var visible = false
    private var shown: String?

    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }

    override func viewDidLoad() {
        super.viewDidLoad()
        overrideUserInterfaceStyle = .dark
        view.backgroundColor = .black
        build()
        NotificationCenter.default.addObserver(
            self, selector: #selector(playbackChanged), name: .playbackChanged, object: nil)
        pull.addTarget(self, action: #selector(panned))
        pull.delegate = self
        view.addGestureRecognizer(pull)
        showNow()
    }

    // MARK: Layout

    private func build() {
        let chevron = round("chevron.down", 17, say("Закрыть", "Close")) { [weak self] in
            buzz(.light)
            self?.close?()
        }
        let route = AVRoutePickerView()
        route.tintColor = .white
        route.activeTintColor = Look.accent
        setUp(more, "ellipsis", 17, say("Ещё", "More")) { [weak self] in
            Store.shared.showActions(.playing, over: self)
        }
        source.text = say("Играет из", "Playing from")
        source.font = .rounded(12, .regular, style: .caption1)
        source.textColor = .white.withAlphaComponent(0.6)
        sourceName.font = .rounded(15, .semibold, style: .subheadline)
        let from = UIStackView(arrangedSubviews: [source, sourceName])
        from.axis = .vertical
        from.alignment = .center
        from.spacing = 1

        setNames(small: false)
        artist.textColor = .white.withAlphaComponent(0.7)
        explicit.tintColor = .white.withAlphaComponent(0.6)
        explicit.preferredSymbolConfiguration = .init(pointSize: 15, weight: .medium)
        explicit.setContentCompressionResistancePriority(.required, for: .horizontal)
        explicit.setContentHuggingPriority(.required, for: .horizontal)
        way.tintColor = .white.withAlphaComponent(0.5)
        way.setContentCompressionResistancePriority(.required, for: .horizontal)
        way.setContentHuggingPriority(.required, for: .horizontal)
        titleRow.accessibilityHint = say("Открывает альбом или поиск", "Opens the album or the search")
        artistRow.accessibilityHint = say("Открывает исполнителя", "Opens the artist")
        let text = UIStackView(arrangedSubviews: [titleRow, artistRow])
        text.alignment = .leading
        text.axis = .vertical
        text.spacing = 2
        setUp(like, "heart", 22, say("Нравится", "Like")) { [weak self] in
            buzz(.light)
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

        setUp(back, "backward.fill", 27, say("Предыдущий трек", "Previous track")) { [weak self] in
            buzz(.medium)
            self?.covers.pressed(forward: false)
            Store.shared.core.previous()
        }
        setUp(forward, "forward.fill", 27, say("Следующий трек", "Next track")) { [weak self] in
            buzz(.medium)
            self?.covers.pressed(forward: true)
            Store.shared.core.next()
        }
        play.addAction(
            UIAction { _ in
                buzz(.medium)
                Store.shared.toggle()
            }, for: .primaryActionTriggered)
        setUp(shuffle, "shuffle", 19, say("Перемешать", "Shuffle")) {
            Store.shared.core.setShuffle(on: !Store.shared.now.shuffle)
        }
        setUp(again, "repeat", 19, say("Повтор", "Repeat")) {
            let order: [Repeat: Repeat] = [.off: .all, .all: .one, .one: .off]
            Store.shared.core.setRepeat(repeat: order[Store.shared.now.`repeat`] ?? .off)
        }
        setUp(queue, "list.bullet", 20, say("Очередь", "Queue")) { [weak self] in
            guard let self else { return }
            buzz(.light)
            self.open(self.side == .queue ? nil : .queue)
        }
        setUp(lyrics, "quote.bubble", 20, say("Текст", "Lyrics")) { [weak self] in
            guard let self else { return }
            buzz(.light)
            self.open(self.side == .lyrics ? nil : .lyrics)
        }
        covers.turned = { forward in
            let core = Store.shared.core
            forward ? core.next() : core.playBefore()
        }

        let transport = UIStackView(arrangedSubviews: [shuffle, back, play, forward, again])
        let tools = UIStackView(arrangedSubviews: [lyrics, route, queue])
        for row in [transport, tools] {
            row.alignment = .center
            row.distribution = .equalSpacing
        }
        for button in [lyrics, queue] {
            button.configuration?.cornerStyle = .fixed
            button.configuration?.background.cornerRadius = 13
        }
        view.add(ground, covers, pane, words, chevron, from, more, text, like, seek, passed, quality, left, transport, tools)
        ground.fill(view)
        small.isHidden = true
        small.isUserInteractionEnabled = true
        small.addGestureRecognizer(
            UITapGestureRecognizer(target: self, action: #selector(closeSide)))
        view.insertSubview(small, aboveSubview: words)
        pane.host = self
        for pane in [pane, words] as [UIView] {
            pane.isHidden = true
            pane.alpha = 0
        }
        // At its start the list leaves a swipe down to the player.
        pane.list.panGestureRecognizer.require(toFail: pull)
        words.scroll.panGestureRecognizer.require(toFail: pull)
        let frontShade = UIView()
        frontShade.backgroundColor = .black.withAlphaComponent(LiveGround.shade)
        front.isUserInteractionEnabled = false
        front.alpha = curtain
        front.add(frontPicture, frontShade)
        view.add(front)
        front.backgroundColor = .black
        for over in [frontPicture, frontShade] { over.fill(front) }
        front.fill(view)
        let safe = UILayoutGuide()
        view.addLayoutGuide(safe)
        edges = [
            safe.topAnchor.constraint(equalTo: view.topAnchor, constant: insets.top),
            safe.leftAnchor.constraint(equalTo: view.leftAnchor, constant: insets.left),
            safe.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -insets.bottom),
            safe.rightAnchor.constraint(equalTo: view.rightAnchor, constant: -insets.right),
        ]
        NSLayoutConstraint.activate(edges)
        let margin: CGFloat = 26
        // What is left over goes around the cover.
        let above = UILayoutGuide()
        let below = UILayoutGuide()
        // Where the names stand under the large cover, also while they are
        // away: the cover keeps its place.
        let names = UILayoutGuide()
        for guide in [above, below, names, head] { view.addLayoutGuide(guide) }
        underCover = [
            text.topAnchor.constraint(equalTo: names.topAnchor),
            text.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: margin),
        ]
        besideCover = [
            text.centerYAnchor.constraint(equalTo: head.centerYAnchor),
            text.leadingAnchor.constraint(equalTo: head.trailingAnchor, constant: 14),
        ]
        NSLayoutConstraint.activate(underCover)
        // The signs stand level with the seek bar, not their touch areas.
        let edge = margin - 11
        let wide = covers.heightAnchor.constraint(
            equalTo: view.widthAnchor, constant: -2 * margin)
        wide.priority = .defaultHigh
        NSLayoutConstraint.activate([
            chevron.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 18),
            chevron.topAnchor.constraint(equalTo: safe.topAnchor, constant: 4),
            more.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -18),
            more.topAnchor.constraint(equalTo: chevron.topAnchor),
            from.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            from.centerYAnchor.constraint(equalTo: chevron.centerYAnchor),
            from.leadingAnchor.constraint(
                greaterThanOrEqualTo: chevron.trailingAnchor, constant: 12),
            from.trailingAnchor.constraint(
                lessThanOrEqualTo: more.leadingAnchor, constant: -12),
            above.topAnchor.constraint(equalTo: chevron.bottomAnchor),
            above.bottomAnchor.constraint(equalTo: covers.topAnchor),
            above.heightAnchor.constraint(greaterThanOrEqualToConstant: 8),
            covers.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            covers.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            wide,
            covers.heightAnchor.constraint(
                lessThanOrEqualTo: view.widthAnchor, constant: -2 * margin),
            below.topAnchor.constraint(equalTo: covers.bottomAnchor),
            below.bottomAnchor.constraint(equalTo: names.topAnchor),
            names.heightAnchor.constraint(equalTo: text.heightAnchor),
            head.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: margin),
            head.topAnchor.constraint(equalTo: chevron.bottomAnchor, constant: 12),
            head.widthAnchor.constraint(equalToConstant: Self.smallSide),
            head.heightAnchor.constraint(equalToConstant: Self.smallSide),
            // Its rows have a margin of their own.
            pane.leadingAnchor.constraint(
                equalTo: safe.leadingAnchor, constant: margin - Look.margin),
            pane.trailingAnchor.constraint(
                equalTo: safe.trailingAnchor, constant: Look.margin - margin),
            pane.topAnchor.constraint(equalTo: head.bottomAnchor, constant: 18),
            pane.bottomAnchor.constraint(equalTo: seek.topAnchor, constant: -8),
            words.leadingAnchor.constraint(equalTo: pane.leadingAnchor),
            words.trailingAnchor.constraint(equalTo: pane.trailingAnchor),
            words.topAnchor.constraint(equalTo: pane.topAnchor),
            words.bottomAnchor.constraint(equalTo: pane.bottomAnchor),
            below.heightAnchor.constraint(equalTo: above.heightAnchor),
            text.trailingAnchor.constraint(equalTo: like.leadingAnchor, constant: -12),
            like.centerYAnchor.constraint(equalTo: text.centerYAnchor),
            like.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -edge),
            seek.topAnchor.constraint(equalTo: names.bottomAnchor, constant: 18),
            seek.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: margin),
            seek.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -margin),
            passed.topAnchor.constraint(equalTo: seek.bottomAnchor, constant: 2),
            passed.leadingAnchor.constraint(equalTo: seek.leadingAnchor),
            left.topAnchor.constraint(equalTo: passed.topAnchor),
            left.trailingAnchor.constraint(equalTo: seek.trailingAnchor),
            quality.centerXAnchor.constraint(equalTo: seek.centerXAnchor),
            quality.centerYAnchor.constraint(equalTo: passed.centerYAnchor),
            transport.topAnchor.constraint(equalTo: passed.bottomAnchor, constant: 16),
            transport.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: edge),
            transport.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -edge),
            tools.topAnchor.constraint(equalTo: transport.bottomAnchor, constant: 22),
            tools.leadingAnchor.constraint(equalTo: transport.leadingAnchor),
            tools.trailingAnchor.constraint(equalTo: transport.trailingAnchor),
            tools.bottomAnchor.constraint(equalTo: safe.bottomAnchor, constant: -10),
        ])
        for (control, side) in [
            (chevron as UIView, 44.0), (more, 44), (like, 46), (back, 60), (play, 84),
            (forward, 60), (shuffle, 46), (again, 46), (route, 46), (queue, 46), (lyrics, 46),
        ] {
            control.widthAnchor.constraint(equalToConstant: side).isActive = true
            control.heightAnchor.constraint(equalToConstant: side).isActive = true
        }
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

    @objc private func playbackChanged() {
        // Closed, it only keeps the next opening ready, and not in the
        // background.
        if visible || UIApplication.shared.applicationState == .active { showNow() }
    }

    private func showNow() {
        let now = Store.shared.now
        guard let song = now.song else {
            if visible { close?() }
            return
        }
        let texts = (song.title, now.error ?? song.artist)
        for (label, text) in [(name, texts.0), (artist, texts.1)] where label.text != text {
            guard visible, shown != nil else {
                label.text = text
                continue
            }
            UIView.transition(
                with: label, duration: 0.3,
                options: [.transitionCrossDissolve, .allowUserInteraction]
            ) { label.text = text }
        }
        if shown != song.id, !small.isHidden { change(small, to: song.coverUrl) }
        shown = song.id
        pane.show()
        words.refresh()
        ground.show(song.coverUrl)
        ground.plays = now.status == .playing
        frontPicture.show(song.coverUrl)
        let plays = now.status == .playing || now.status == .loading
        play.sign = now.status == .playing ? .pause : now.status == .loading ? .loading : .play
        like.configuration?.image = UIImage(systemName: song.liked ? "heart.fill" : "heart")
        like.configuration?.baseForegroundColor = song.liked ? .systemPink : .white
        // They keep their places: the row stands still.
        for button in [shuffle, again] {
            button.isEnabled = !now.endless
            button.alpha = now.endless ? 0.3 : 1
        }
        explicit.isHidden = !song.explicit
        titleRow.accessibilityLabel = song.title
        artistRow.accessibilityLabel = texts.1
        // In place of the artist it may say what has gone wrong.
        artistRow.isEnabled = now.error == nil && !song.artist.isEmpty
        way.isHidden = !artistRow.isEnabled
        sourceName.text = now.fromTitle
        source.superview?.isHidden = now.fromTitle.isEmpty
        shuffle.configuration?.baseForegroundColor = now.shuffle ? Look.accent : .white
        again.configuration?.image = UIImage(
            systemName: now.`repeat` == .one ? "repeat.1" : "repeat")
        again.configuration?.baseForegroundColor = now.`repeat` == .off ? .white : Look.accent
        seek.maximumValue = Float(max(song.seconds, 1))
        let coming = Store.shared.core.upcoming(limit: 3).map(\.song)
        covers.show(
            song, before: Store.shared.core.songBefore(), after: coming.first, playing: plays)
        // Presses in a row find their covers ready.
        for next in coming.dropFirst() { CoverPager.prepare(next) }
        showPosition()
        tick(now.status == .playing)
    }

    private func finishSeeking() {
        seeking = false
        Store.shared.core.seek(position: Double(seek.value))
    }

    private func showPosition() {
        // Measured as it plays: nobody tells when it is known.
        quality.show(Store.shared.core.quality(), animated: visible)
        guard !seeking else { return }
        let position = Store.shared.core.now().position
        seek.value = Float(position)
        showTimes(position)
        words.follow(position)
    }

    private func showTimes(_ position: Double) {
        let whole = Double(Store.shared.now.song?.seconds ?? 0)
        let texts = (Look.time(position), "−" + Look.time(whole - position))
        if passed.text != texts.0 { passed.text = texts.0 }
        if left.text != texts.1 { left.text = texts.1 }
    }

    /// The bar moves a few times a second, and only while it can be seen.
    private func tick(_ on: Bool) {
        let wanted = on && visible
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

    /// It is about to be seen.
    func rise() {
        guard !visible else { return }
        showNow()
        visible = true
        covers.seen = true
        ground.seen = true
        tick(Store.shared.now.status == .playing)
    }

    func gone() {
        visible = false
        covers.seen = false
        ground.seen = false
        tick(false)
        // It opens with the cover again.
        open(nil, animated: false)
    }

    override func accessibilityPerformEscape() -> Bool {
        close?()
        return true
    }

    @objc private func panned() { pulled?(Pull(pull)) }

    // MARK: The queue and the lyrics

    @objc private func closeSide() {
        buzz(.light)
        open(nil)
    }

    private func pane(of side: Side) -> any PlayerPane { side == .queue ? pane : words }

    private func light() {
        for (button, own) in [(queue, Side.queue), (lyrics, .lyrics)] {
            button.configuration?.background.backgroundColor =
                side == own ? .white.withAlphaComponent(0.2) : .clear
        }
    }

    /// One gives its place to the other; the small cover stands.
    private func turn(from old: Side, to new: Side) {
        side = new
        light()
        let (from, to) = (pane(of: old), pane(of: new))
        from.active = false
        to.active = true
        to.transform = .identity
        to.isHidden = false
        UIView.animate(
            withDuration: 0.25, delay: 0, options: [.allowUserInteraction, .beginFromCurrentState]
        ) {
            from.alpha = 0
            to.alpha = 1
        } completion: { _ in
            if self.side != old { from.isHidden = true }
        }
    }

    private func change(_ picture: Picture, to address: String?) {
        UIView.transition(
            with: picture, duration: 0.3,
            options: [.transitionCrossDissolve, .allowUserInteraction]
        ) { picture.show(address) }
    }

    /// Beside the small cover they are as the rows under them, a little larger.
    private func setNames(small: Bool) {
        name.font = .rounded(small ? 17 : 22, .bold, style: small ? .headline : .title2)
        artist.font = .rounded(small ? 14 : 17, .regular, style: small ? .subheadline : .body)
        way.preferredSymbolConfiguration = .init(pointSize: small ? 10 : 12, weight: .semibold)
    }

    private func open(_ new: Side?, animated: Bool = true) {
        guard new != side else { return }
        if let side, let new { return turn(from: side, to: new) }
        guard let pane = (new ?? side).map(pane(of:)) else { return }
        let open = new != nil
        // Turned round on its way, it goes on from where it is.
        switching?.stopAnimation(true)
        switching = nil
        view.layoutIfNeeded()
        if small.isHidden {
            small.show(Store.shared.now.song?.coverUrl)
            small.frame = open ? largePlace : head.layoutFrame
            small.layer.cornerRadius = open ? CoverPager.radius : Self.smallRadius
            small.alpha = 1
            small.isHidden = false
        }
        side = new
        light()
        pane.active = open
        if open {
            if pane.isHidden { pane.transform = .init(translationX: 0, y: 36) }
            pane.isHidden = false
        }
        if animated {
            for label in [name, artist] {
                UIView.transition(
                    with: label, duration: 0.25,
                    options: [.transitionCrossDissolve, .allowUserInteraction],
                    animations: {})
            }
        }
        setNames(small: open)
        NSLayoutConstraint.deactivate(open ? underCover : besideCover)
        NSLayoutConstraint.activate(open ? besideCover : underCover)
        let move = {
            self.view.layoutIfNeeded()
            self.small.frame = self.coverPlace
            self.small.layer.cornerRadius = self.coverRadius
            pane.transform = open ? .identity : .init(translationX: 0, y: 36)
        }
        guard animated else {
            move()
            pane.alpha = open ? 1 : 0
            covers.alpha = open ? 0 : 1
            settleSide()
            return
        }
        UIView.animate(
            withDuration: open ? 0.3 : 0.15, delay: open ? 0.12 : 0,
            options: [.allowUserInteraction, .beginFromCurrentState]
        ) { pane.alpha = open ? 1 : 0 }
        if open {
            // The neighbours go; the one that plays is the small one now.
            UIView.animate(withDuration: 0.15) { self.covers.alpha = 0 }
        }
        let animator = UIViewPropertyAnimator(
            duration: 0.5, timingParameters: UISpringTimingParameters(duration: 0.5, bounce: 0.06))
        animator.addAnimations(move)
        animator.addCompletion { [weak self] _ in
            guard let self else { return }
            self.switching = nil
            guard self.side == nil else { return }
            UIView.animate(withDuration: 0.15, delay: 0, options: .allowUserInteraction) {
                self.covers.alpha = self.coversAlpha
            } completion: { _ in
                if self.switching == nil { self.settleSide() }
            }
        }
        switching = animator
        FullRate.shared.hold(for: 0.9)
        animator.startAnimation()
    }

    private func settleSide() {
        guard side == nil else { return }
        small.isHidden = true
        pane.isHidden = true
        words.isHidden = true
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        if side != nil, switching == nil { small.frame = head.layoutFrame }
    }
}

/// A line of words that leads somewhere.
private final class WayRow: UIControl {
    init(_ views: [UIView], spacing: CGFloat, act: @escaping () -> Void) {
        super.init(frame: .zero)
        let row = UIStackView(arrangedSubviews: views)
        row.spacing = spacing
        row.alignment = .center
        row.isUserInteractionEnabled = false
        add(row)
        row.fill(self)
        isAccessibilityElement = true
        accessibilityTraits = .button
        addAction(UIAction { _ in act() }, for: .touchUpInside)
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { alpha = isHighlighted ? 0.5 : 1 }
    }

    /// Short names are not hard to hit.
    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        bounds.insetBy(dx: -10, dy: -1).contains(point)
    }
}

extension PlayerController: UIGestureRecognizerDelegate {
    func gestureRecognizer(
        _ gesture: UIGestureRecognizer, shouldReceive touch: UITouch
    ) -> Bool {
        if side == .queue, pane.movesRow(touch) { return false }
        return touch.view?.isDescendant(of: seek) != true
    }

    func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard pull.way(in: view).isDown else { return false }
        guard let open = side.map(pane(of:)) else { return true }
        return !open.bounds.contains(pull.location(in: open)) || open.atTop
    }
}

extension UIPanGestureRecognizer {
    /// Where the finger went since it came down.
    func way(in view: UIView) -> CGVector {
        let moved = translation(in: view)
        let way = moved == .zero ? velocity(in: view) : moved
        return CGVector(dx: way.x, dy: way.y)
    }
}

extension CGVector {
    /// More down than aside. What is not turns the covers, so that every way
    /// of the finger does one or the other.
    fileprivate var isDown: Bool { dy > 0 && dy >= abs(dx) * 0.8 }
}

/// The playing track's cover between its neighbours, turned with a finger
/// either way. While paused it is smaller, and the neighbours show.
final class CoverPager: UIView, UIGestureRecognizerDelegate {
    var turned: ((_ forward: Bool) -> Void)?
    /// Unseen, the covers change at once.
    var seen = false
    /// Where the playing one stands at rest.
    var coverPlace: CGRect {
        let side = rest.side
        return CGRect(
            x: bounds.midX - side / 2, y: bounds.midY - side / 2, width: side, height: side)
    }

    /// How the covers stand: their side, the way from one to the next, and
    /// how far the middle one is from its place.
    private struct Stand: Equatable {
        var side: CGFloat = 0
        var step: CGFloat = 0
        var shift: CGFloat = 0
    }

    private static let gap: CGFloat = 14
    static let cover: CGFloat = 400
    static let radius: CGFloat = 22
    private static let middle = 2
    /// Two on either side of the playing one: the outer ones are still on
    /// their way out when tracks are turned quickly.
    private var pictures = (0..<5).map { _ in Picture(side: cover, radius: radius) }
    private var songs = [Song?](repeating: nil, count: 5)
    private var around: (before: Song?, after: Song?)
    private var playing = true
    private var stand = Stand()
    private var laid = CGSize.zero
    private var moving: UIViewPropertyAnimator?
    /// The place of the cover that leaves. It keeps its picture until it has.
    private var leaving: Int?
    private var held: CGFloat = 0
    private var back = false
    private let pan = UIPanGestureRecognizer()

    override init(frame: CGRect) {
        super.init(frame: frame)
        pictures.forEach(addSubview)
        pan.addTarget(self, action: #selector(panned))
        pan.delegate = self
        addGestureRecognizer(pan)
    }

    required init?(coder: NSCoder) { fatalError() }

    static func prepare(_ song: Song) {
        guard let address = song.coverUrl else { return }
        Task { _ = await Pictures.shared.load(address, side: cover) }
    }

    // MARK: Places

    private var rest: Stand {
        let side = bounds.height * (playing ? 1 : 0.84)
        // Playing, the neighbours wait beyond the edges of the screen.
        return Stand(side: side, step: (playing ? max(bounds.width, side) : side) + Self.gap)
    }

    private func place(_ new: Stand) {
        stand = new
        for (index, picture) in pictures.enumerated() {
            picture.bounds.size = CGSize(width: new.side, height: new.side)
            let aside = CGFloat(index - Self.middle) * new.step + new.shift
            picture.center = CGPoint(x: bounds.midX + aside, y: bounds.midY)
            // The one that plays is the brightest.
            picture.alpha = 1 - 0.4 * (abs(aside) / max(new.step, 1)).clamped(0...1)
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.size != laid else { return }
        laid = bounds.size
        stop()
        place(rest)
        land()
    }

    /// Takes the covers where they are seen now, to go on from there.
    private func stop() {
        guard let moving else { return }
        self.moving = nil
        moving.stopAnimation(true)
        let (main, next) = (pictures[Self.middle], pictures[Self.middle + 1])
        stand = Stand(
            side: main.bounds.width, step: next.center.x - main.center.x,
            shift: main.center.x - bounds.midX)
    }

    private func land() {
        leaving = nil
        putAround()
    }

    /// Goes to its place with the speed the finger left it.
    private func settle(speed: CGFloat = 0) {
        stop()
        let goal = rest
        guard goal != stand else { return land() }
        guard seen else {
            place(goal)
            return land()
        }
        let way = goal.shift - stand.shift
        let pace = abs(way) > 1 ? (speed / way).clamped(0...18) : 0
        let spring = UISpringTimingParameters(
            duration: 0.5, bounce: 0.04, initialVelocity: CGVector(dx: pace, dy: 0))
        let animator = UIViewPropertyAnimator(duration: 0.5, timingParameters: spring)
        animator.addAnimations { self.place(goal) }
        animator.addCompletion { [weak self] _ in
            self?.moving = nil
            self?.land()
        }
        moving = animator
        FullRate.shared.hold(for: 0.9)
        animator.startAnimation()
    }

    // MARK: Tracks

    private func put(_ song: Song?, at place: Int) {
        songs[place] = song
        pictures[place].show(song?.coverUrl)
        pictures[place].isHidden = song == nil
    }

    private func putAround() {
        for (place, song) in [(Self.middle - 1, around.before), (Self.middle + 1, around.after)]
        where place != leaving { put(song, at: place) }
    }

    /// A button asks for the next track or the one before. Only tells two
    /// equal neighbours apart.
    func pressed(forward: Bool) { back = !forward }

    func show(_ song: Song, before: Song?, after: Song?, playing now: Bool) {
        around = (before, after)
        let turns = now != playing
        playing = now
        let old = songs[Self.middle]
        if let old, old.id != song.id, seen {
            // However the track came, its cover comes the way it lies.
            let goesBack =
                songs[Self.middle - 1]?.id == song.id
                && (songs[Self.middle + 1]?.id != song.id || back)
            back = false
            put(song, at: Self.middle + (goesBack ? -1 : 1))
            roll(forward: !goesBack)
            putAround()
            return
        }
        put(song, at: Self.middle)
        putAround()
        if turns { settle() }
    }

    /// The neighbour becomes the middle one where it is, and goes on from
    /// there: a turn can follow another before that one has ended.
    private func roll(forward: Bool, speed: CGFloat = 0) {
        stop()
        var new = stand
        if forward {
            pictures.append(pictures.removeFirst())
            songs.append(songs.removeFirst())
            new.shift += new.step
        } else {
            pictures.insert(pictures.removeLast(), at: 0)
            songs.insert(songs.removeLast(), at: 0)
            new.shift -= new.step
        }
        leaving = Self.middle + (forward ? -1 : 1)
        place(new)
        settle(speed: speed)
    }

    // MARK: The finger

    /// UIKit asks a view about every gesture over it, those of the views
    /// around it too: the swipe that closes the player is not for it to refuse.
    override func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard gesture === pan else { return true }
        let way = pan.way(in: self)
        return !way.isDown && abs(way.dx) > abs(way.dy)
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        let speed = pan.velocity(in: self).x
        switch pan.state {
        case .began:
            stop()
            held = stand.shift
            pan.setTranslation(.zero, in: self)
            FullRate.shared.hold(for: 0.3)
        case .changed:
            FullRate.shared.hold(for: 0.3)
            let shift = held + pan.translation(in: self).x
            var new = rest
            // With nothing there the cover follows the finger reluctantly.
            new.shift = neighbour(shift) == nil ? shift * 0.35 : shift
            place(new)
        case .ended:
            let shift = stand.shift
            let far = abs(shift) > stand.side * 0.28 || abs(speed) > 500
            guard shift != 0, neighbour(shift) != nil, far, shift * speed >= 0 else {
                return settle(speed: speed)
            }
            let forward = shift < 0
            buzz(.medium)
            roll(forward: forward, speed: speed)
            // What lies behind it is known once the track has changed.
            put(nil, at: Self.middle + (forward ? 1 : -1))
            around = (nil, nil)
            // The cover goes first: starting the track does not hold it up.
            CATransaction.flush()
            turned?(forward)
        case .cancelled, .failed: settle()
        default: break
        }
    }

    private func neighbour(_ shift: CGFloat) -> Song? {
        songs[Self.middle + (shift < 0 ? 1 : -1)]
    }
}
