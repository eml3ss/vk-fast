// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// The tabs, and over them the player: a card between the mini player and the
/// whole screen. A finger takes it either way and may catch it on its way.
/// The system's zoom transition follows the finger only when it closes.
final class Shell: UIViewController {
    /// Where the card is: how much it has grown, from the mini player (0) to
    /// the whole screen (1), and how far it is pulled down.
    private struct Flight {
        var grown: CGFloat = 0
        var drag: CGFloat = 0
    }

    /// Pulled up this far, or thrown up this fast, the player opens.
    private static let openWay: CGFloat = 80
    private static let openSpeed: CGFloat = 300
    private static let closeWay: CGFloat = 120
    private static let closeSpeed: CGFloat = 900
    private static let radius: CGFloat = 44
    private static let dimmed: CGFloat = 0.35

    private let tabs = MainTabs.make()
    private let player = PlayerController()
    private let dim = UIView()
    private let card = UIView()
    /// The cover on its way between the two players.
    private let flying = Picture(side: CoverPager.cover, radius: 8)
    private var flight = Flight()
    private var held = Flight()
    private var opened = false
    private var moving: UIViewPropertyAnimator?
    private var fades: [UIViewPropertyAnimator] = []
    /// The mini player and its cover, and the player's cover at full size.
    private var small = CGRect.zero
    private var smallCover = CGRect.zero
    private var bigCover = CGRect.zero
    private var bigRadius = CoverPager.radius

    override var childForStatusBarStyle: UIViewController? { opened ? player : tabs }

    override func viewDidLoad() {
        super.viewDidLoad()
        addChild(tabs)
        tabs.view.frame = view.bounds
        tabs.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(tabs.view)
        tabs.didMove(toParent: self)

        dim.backgroundColor = .black
        dim.alpha = 0
        dim.isUserInteractionEnabled = false
        card.clipsToBounds = true
        card.layer.cornerCurve = .continuous
        card.accessibilityViewIsModal = true
        card.isHidden = true
        flying.isHidden = true
        for part in [dim, card, flying] { view.addSubview(part) }

        tabs.mini.open = { [weak self] in self?.open() }
        tabs.mini.pulled = { [weak self] in self?.pulledUp($0) }
        player.close = { [weak self] in self?.settle(open: false) }
        player.pulled = { [weak self] in self?.pulledDown($0) }
        NotificationCenter.default.addObserver(
            self, selector: #selector(showPlayback), name: .playbackChanged, object: nil)
        // Made before it is asked for: building it would hold up its opening.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.prepare() }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        dim.frame = view.bounds
        player.insets = view.safeAreaInsets
        if opened, moving == nil, flight.grown == 1, flight.drag == 0,
            card.frame != view.bounds
        {
            lay(flight)
            card.layer.cornerRadius = 0
        }
    }

    @objc private func showPlayback() {
        if !flying.isHidden { flying.show(Store.shared.now.song?.coverUrl) }
    }

    private func prepare() {
        guard player.parent == nil else { return }
        addChild(player)
        player.insets = view.safeAreaInsets
        player.view.translatesAutoresizingMaskIntoConstraints = true
        player.view.autoresizingMask = []
        player.view.bounds = CGRect(origin: .zero, size: view.bounds.size)
        card.addSubview(player.view)
        player.didMove(toParent: self)
    }

    // MARK: Places

    /// Learns where everything is, right before the card sets off.
    private func measure() {
        let mini = tabs.mini
        if mini.window != nil {
            small = mini.convert(mini.bounds, to: view)
            smallCover = mini.convert(mini.coverPlace, to: view)
        } else {
            small = CGRect(x: 0, y: view.bounds.height, width: view.bounds.width, height: 1)
            smallCover = CGRect(x: 12, y: view.bounds.height, width: 34, height: 34)
        }
        player.view.bounds = CGRect(origin: .zero, size: view.bounds.size)
        player.view.layoutIfNeeded()
        bigCover = player.coverPlace
        bigRadius = player.coverRadius
    }

    private func lay(_ new: Flight) {
        flight = new
        let full = view.bounds
        let part = new.grown
        let frame = small.toward(full.offsetBy(dx: 0, dy: new.drag), part)
        card.frame = frame
        card.layer.cornerRadius = (small.height / 2).toward(Self.radius, part)
        // The player hangs from the card's top, as wide as the card.
        let scale = frame.width / max(full.width, 1)
        player.view.transform = .init(scaleX: scale, y: scale)
        player.view.center = CGPoint(x: frame.width / 2, y: full.height * scale / 2)
        flying.frame = smallCover.toward(bigCover.offsetBy(dx: 0, dy: new.drag), part)
        flying.layer.cornerRadius = CGFloat(8).toward(bigRadius, part)
        dim.alpha = Self.dimmed * part * (1 - new.drag / max(full.height, 1))
    }

    /// Takes the card where it is seen now.
    private func stop() {
        fades.forEach { $0.stopAnimation(true) }
        fades = []
        guard let moving else { return }
        self.moving = nil
        moving.stopAnimation(true)
        let frame = card.frame
        let part = ((frame.height - small.height) / max(view.bounds.height - small.height, 1))
            .clamped(0...1)
        flight = Flight(
            grown: part,
            drag: part > 0.05 ? max(0, (frame.minY - small.minY * (1 - part)) / part) : 0)
    }

    /// The card comes into being in the mini player's place.
    private func begin() {
        guard card.isHidden else { return }
        prepare()
        player.rise()
        measure()
        card.isHidden = false
        card.alpha = 0
        player.curtain = 1
        takeCover()
        lay(Flight())
    }

    /// The cover leaves the player's row and flies on its own.
    private func takeCover() {
        guard flying.isHidden else { return }
        flying.show(Store.shared.now.song?.coverUrl)
        flying.isHidden = false
        player.coversAlpha = 0
    }

    /// The page of a card in the tab that is open; the player goes down over
    /// it.
    func open(_ page: Card) {
        guard let pages = tabs.selectedViewController as? UINavigationController else { return }
        if (pages.topViewController as? CardScreen)?.card.id != page.id {
            pages.pushViewController(screen(for: page), animated: !opened)
        }
        if opened { settle(open: false) }
    }

    /// What is found by these words; the player goes down over it.
    func search(for text: String) {
        tabs.search(for: text)
        if opened { settle(open: false) }
    }

    // MARK: Motion

    private func open() {
        guard Store.shared.now.song != nil, !opened else { return }
        begin()
        buzz(.light)
        settle(open: true)
    }

    /// Goes on to the screen or into the mini player at the finger's `speed`,
    /// which is down the screen.
    private func settle(open: Bool, speed: CGFloat = 0) {
        guard !card.isHidden else { return }
        stop()
        if !open {
            // The tab bar or the cover may have changed since it was opened.
            if flight.grown == 1 {
                measure()
                lay(flight)
            }
            takeCover()
        }
        if opened != open {
            opened = open
            UIView.animate(withDuration: 0.3) { self.setNeedsStatusBarAppearanceUpdate() }
        }
        let way = (open ? 0 : small.minY) - card.frame.minY
        // Faster than this it would pass its place.
        let pace = abs(way) > 1 ? (speed / way).clamped(-12...12) : 0
        // Sizes take the length of the vector, places its parts: along one
        // axis the two stay together.
        let spring = UISpringTimingParameters(
            duration: 0.46, bounce: 0, initialVelocity: CGVector(dx: 0, dy: pace))
        let animator = UIViewPropertyAnimator(duration: 0.46, timingParameters: spring)
        animator.addAnimations { self.lay(Flight(grown: open ? 1 : 0)) }
        animator.addCompletion { [weak self] _ in
            self?.moving = nil
            self?.land()
        }
        let near = flight.grown < 0.05
        if open {
            fade(0.12) { self.card.alpha = 1 }
            fade(0.28, after: near ? 0.1 : 0) { self.player.curtain = 0 }
        } else {
            fade(0.18) { self.player.curtain = 1 }
            // In its place first, and only then does the glass show.
            fade(0.2, after: near ? 0 : 0.34) { self.card.alpha = 0 }
        }
        moving = animator
        FullRate.shared.hold(for: 0.9)
        animator.startAnimation()
    }

    private func fade(
        _ seconds: TimeInterval, after delay: TimeInterval = 0, _ change: @escaping () -> Void
    ) {
        let animator = UIViewPropertyAnimator(
            duration: seconds, curve: .easeInOut, animations: change)
        fades.append(animator)
        animator.startAnimation(afterDelay: delay)
    }

    private func land() {
        if opened {
            // Square where the screen's own corners hide it.
            card.layer.cornerRadius = 0
            UIView.animate(withDuration: 0.15, delay: 0, options: .allowUserInteraction) {
                self.player.coversAlpha = 1
            } completion: { _ in
                // Unless it is off again.
                if self.opened, self.moving == nil, self.flight.grown == 1 {
                    self.flying.isHidden = true
                }
            }
        } else {
            card.isHidden = true
            flying.isHidden = true
            player.gone()
        }
    }

    // MARK: The finger

    /// On the mini player: the card's top goes with it.
    private func pulledUp(_ pull: Pull) {
        let lifted = -pull.moved
        switch pull.state {
        case .began:
            guard Store.shared.now.song != nil else { return }
            begin()
            stop()
            held = flight
        case .changed:
            guard !card.isHidden else { return }
            FullRate.shared.hold(for: 0.3)
            let part = (held.grown + lifted / max(small.minY, 1)).clamped(0...1)
            lay(Flight(grown: part))
            card.alpha = held.grown > 0.05 ? 1 : (lifted / 12).clamped(0...1)
            player.curtain = 1 - ((part - 0.25) / 0.45).clamped(0...1)
        case .ended:
            let up = -pull.speed
            let opens = up > Self.openSpeed || (lifted > Self.openWay && up > -Self.openSpeed)
            if opens { buzz(.light) }
            settle(open: opens, speed: pull.speed)
        default: settle(open: false)
        }
    }

    /// On the player.
    private func pulledDown(_ pull: Pull) {
        switch pull.state {
        case .began:
            stop()
            card.alpha = 1
            held = flight
        case .changed:
            FullRate.shared.hold(for: 0.3)
            lay(Flight(grown: held.grown, drag: max(0, held.drag + pull.moved)))
        case .ended:
            let closes =
                flight.grown < 0.5 || flight.drag > Self.closeWay || pull.speed > Self.closeSpeed
            if closes { buzz(.light) }
            settle(open: !closes, speed: pull.speed)
        default: settle(open: true)
        }
    }
}

/// A finger that pulls the player up or down, in points of the screen.
struct Pull {
    let state: UIGestureRecognizer.State
    let moved: CGFloat
    let speed: CGFloat

    @MainActor
    init(_ pan: UIPanGestureRecognizer) {
        // What it is on moves with it: the window does not.
        state = pan.state
        if state == .began { pan.setTranslation(.zero, in: nil) }
        moved = pan.translation(in: nil).y
        speed = pan.velocity(in: nil).y
    }
}

extension CGFloat {
    fileprivate func toward(_ other: CGFloat, _ part: CGFloat) -> CGFloat {
        self + (other - self) * part
    }
}

extension CGRect {
    fileprivate func toward(_ other: CGRect, _ part: CGFloat) -> CGRect {
        CGRect(
            x: minX.toward(other.minX, part), y: minY.toward(other.minY, part),
            width: width.toward(other.width, part), height: height.toward(other.height, part))
    }
}
