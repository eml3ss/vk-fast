// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What the player shows in place of the large cover.
protocol PlayerPane: UIView {
    /// Hidden, it follows nothing.
    var active: Bool { get set }
    /// At its start a swipe down is for the player.
    var atTop: Bool { get }
}

/// What is in it melts away at the top and the bottom instead of being cut.
final class FadingView: UIView {
    private let fade = CAGradientLayer()

    init() {
        super.init(frame: .zero)
        fade.colors = [UIColor.clear, .black, .black, .clear].map(\.cgColor)
        layer.mask = fade
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        let tall = max(bounds.height, 1)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        fade.frame = bounds
        fade.locations = [0, NSNumber(value: 8 / tall), NSNumber(value: 1 - 44 / tall), 1]
        CATransaction.commit()
    }
}

extension LyricsSource {
    var name: String {
        switch self {
        case .lrclib: "LRCLIB"
        case .vk: "VK"
        case .musixmatch: "Musixmatch"
        case .netEase: "NetEase"
        case .genius: "Genius"
        }
    }
}

/// The words of the playing song, in the player itself. Timed ones go along
/// with the music, and a tap on a line plays from there.
final class LyricsPane: UIView, UIScrollViewDelegate, PlayerPane {
    let scroll = UIScrollView()
    var active = false {
        didSet {
            guard active, !oldValue else { return }
            loose = nil
            update(jump: true)
        }
    }
    var atTop: Bool { scroll.contentOffset.y <= 0 }

    /// A line lights up a little before it is sung: the eye needs its time.
    private static let ahead = 0.2
    /// How long the listener's own scrolling is left alone.
    private static let pause: CFTimeInterval = 3
    private static let dim: CGFloat = 0.38
    /// Of the lines around while the listener reads on by hand.
    private static let bright: CGFloat = 0.8
    private static let small: CGFloat = 0.95

    private let source = UIButton(configuration: .plain())
    private let frameView = FadingView()
    private lazy var state = StateView { Store.shared.core.findLyricsAgain() }
    private var shown: SongLyrics?
    private var labels: [UILabel] = []
    private var times: [Double] = []
    private var timed = false
    private var current: Int?
    private var laid = CGSize.zero
    /// The listener scrolls by hand until then; endless under the finger.
    private var loose: CFTimeInterval?
    /// All the lines are lit, to be read.
    private var reading = false

    init() {
        super.init(frame: .zero)
        let name = UILabel()
        name.text = say("Текст", "Lyrics")
        name.font = .rounded(19, .bold, style: .title3)
        source.configuration?.baseForegroundColor = .secondaryLabel
        source.configuration?.contentInsets = .init(top: 6, leading: 8, bottom: 6, trailing: 0)
        source.configuration?.indicator = .popup
        source.configuration?.imagePadding = 6
        source.configuration?.titleTextAttributesTransformer = .init { old in
            var new = old
            new.font = .rounded(14, .medium, style: .footnote)
            return new
        }
        source.showsMenuAsPrimaryAction = true
        source.accessibilityLabel = say("Источник текста", "Lyrics source")
        scroll.showsVerticalScrollIndicator = false
        scroll.alwaysBounceVertical = true
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.delegate = self
        scroll.addGestureRecognizer(
            UITapGestureRecognizer(target: self, action: #selector(tapped)))
        state.isHidden = true
        frameView.add(scroll)
        scroll.fill(frameView)
        add(name, source, frameView, state)
        NSLayoutConstraint.activate([
            name.topAnchor.constraint(equalTo: topAnchor),
            name.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Look.margin),
            source.centerYAnchor.constraint(equalTo: name.centerYAnchor),
            source.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -Look.margin),
            frameView.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 8),
            frameView.leadingAnchor.constraint(equalTo: leadingAnchor),
            frameView.trailingAnchor.constraint(equalTo: trailingAnchor),
            frameView.bottomAnchor.constraint(equalTo: bottomAnchor),
            state.centerYAnchor.constraint(equalTo: frameView.centerYAnchor),
            state.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 40),
            state.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -40),
        ])
        NotificationCenter.default.addObserver(
            self, selector: #selector(refresh), name: .lyricsChanged, object: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    // MARK: What is shown

    /// Asks what there is, which also starts the search for a new song.
    @objc func refresh() { update(jump: false) }

    /// `jump`: to the line that is sung, rather than glide there.
    private func update(jump: Bool) {
        guard active else { return }
        var jump = jump
        let new = Store.shared.core.lyrics()
        defer { follow(Store.shared.core.now().position, animated: !jump) }
        guard new != shown else { return }
        let old = shown
        shown = new
        showSource()
        if old?.song != new?.song { loose = nil }
        if old?.song != new?.song || old?.lines != new?.lines || old?.timed != new?.timed {
            write(new)
            jump = true
        }
        state.isHidden = !labels.isEmpty || new == nil
        guard labels.isEmpty, let new else { return }
        if new.instrumental {
            state.tell(say("Здесь только музыка", "Just the music here"))
        } else if new.loading {
            state.show(nil)
        } else {
            state.show(new.error ?? say("Текста нет", "No lyrics"))
        }
    }

    private func showSource() {
        let now = shown
        source.configuration?.title = now?.source?.name ?? say("Источник", "Source")
        source.configuration?.showsActivityIndicator =
            now?.loading == true && now?.lines.isEmpty == false
        let picked = now?.picked == true
        let inOrder = UIAction(
            title: say("По порядку из настроек", "In the order from Settings"),
            state: picked ? .off : .on
        ) { _ in Store.shared.core.pickLyricsSource(source: nil) }
        let each = Preferences.shared.lyricsOrder.map { one in
            UIAction(title: one.name, state: picked && now?.source == one ? .on : .off) { _ in
                Store.shared.core.pickLyricsSource(source: one)
            }
        }
        source.menu = UIMenu(
            title: say("Для этого трека", "For this track"),
            children: [inOrder, UIMenu(options: .displayInline, children: each)])
    }

    private func write(_ lyrics: SongLyrics?) {
        labels.forEach { $0.removeFromSuperview() }
        labels = []
        times = []
        current = nil
        reading = false
        timed = lyrics?.timed == true
        let lines = lyrics?.instrumental == true ? [] : lyrics?.lines ?? []
        let texts: [String]
        if timed {
            texts = lines.map { $0.text.isEmpty ? "♪" : $0.text }
            times = lines.map { $0.at ?? 0 }
        } else {
            // A verse at a time: nothing moves among its lines.
            texts = lines.map(\.text).split { $0.isEmpty }.map { $0.joined(separator: "\n") }
        }
        labels = texts.map { text in
            let label = UILabel()
            label.numberOfLines = 0
            label.textColor = .white
            label.font =
                timed ? .rounded(25, .bold, style: .title2) : .rounded(18.5, .semibold, style: .body)
            label.text = text
            label.layer.anchorPoint = CGPoint(x: 0, y: 0.5)
            label.alpha = timed ? Self.dim : 0.92
            if timed {
                label.transform = .init(scaleX: Self.small, y: Self.small)
                label.accessibilityTraits = .button
            }
            scroll.addSubview(label)
            return label
        }
        laid = .zero
        layLines()
        scroll.setContentOffset(.zero, animated: false)
        scroll.alpha = 0
        UIView.animate(withDuration: 0.3, delay: 0, options: .allowUserInteraction) {
            self.scroll.alpha = 1
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        frameView.layoutIfNeeded()
        layLines()
    }

    private func layLines() {
        let size = scroll.bounds.size
        guard size != laid, size.width > 0 else { return }
        laid = size
        let width = size.width - 2 * Look.margin
        let gap: CGFloat = timed ? 15 : 22
        var y: CGFloat = 10
        for label in labels {
            let tall = label.sizeThatFits(CGSize(width: width, height: .infinity)).height
            label.bounds = CGRect(x: 0, y: 0, width: width, height: tall)
            label.center = CGPoint(x: Look.margin, y: y + tall / 2)
            y += tall + gap
        }
        scroll.contentSize = CGSize(width: size.width, height: y)
        // The last line comes up as high as the others.
        scroll.contentInset.bottom = timed ? size.height * 0.6 : 40
        if let current, loose == nil { scroll.contentOffset.y = offset(of: current) }
    }

    // MARK: Along with the music

    func follow(_ position: Double, animated: Bool = true) {
        guard active, timed, !labels.isEmpty else { return }
        // How many have begun.
        var (low, high) = (0, times.count)
        while low < high {
            let middle = (low + high) / 2
            if times[middle] <= position + Self.ahead { low = middle + 1 } else { high = middle }
        }
        let new = low > 0 ? low - 1 : nil
        if let until = loose, !scroll.isTracking, CACurrentMediaTime() > until { loose = nil }
        let back = reading && loose == nil
        guard new != current || back || !animated else { return }
        let old = current
        current = new
        let change = {
            if back {
                self.reading = false
                for label in self.labels { label.alpha = Self.dim }
            }
            if let old, old != new { self.light(old, false) }
            if let new { self.light(new, true) }
            if self.loose == nil { self.scroll.contentOffset.y = self.offset(of: new ?? 0) }
        }
        guard animated, window != nil else { return change() }
        FullRate.shared.hold(for: 0.7)
        UIView.animate(
            springDuration: 0.6, bounce: 0.05, options: [.allowUserInteraction],
            animations: change)
    }

    private func light(_ index: Int, _ on: Bool) {
        guard labels.indices.contains(index) else { return }
        labels[index].alpha = on ? 1 : reading ? Self.bright : Self.dim
        labels[index].transform = on ? .identity : .init(scaleX: Self.small, y: Self.small)
    }

    /// Where the line stands in the upper part of the pane.
    private func offset(of index: Int) -> CGFloat {
        guard labels.indices.contains(index) else { return 0 }
        let label = labels[index]
        let top = label.center.y - label.bounds.height / 2
        let most = scroll.contentSize.height + scroll.contentInset.bottom - scroll.bounds.height
        return (top - scroll.bounds.height * 0.24).clamped(0...max(0, most))
    }

    @objc private func tapped(_ tap: UITapGestureRecognizer) {
        guard timed else { return }
        let place = tap.location(in: scroll)
        guard let index = labels.firstIndex(where: { $0.frame.insetBy(dx: 0, dy: -7).contains(place) })
        else { return }
        buzz(.light)
        loose = nil
        Store.shared.core.seek(position: times[index])
        follow(times[index])
    }

    func scrollViewWillBeginDragging(_ scroll: UIScrollView) {
        loose = .infinity
        guard timed, !reading else { return }
        reading = true
        UIView.animate(
            withDuration: 0.25, delay: 0, options: [.allowUserInteraction, .beginFromCurrentState]
        ) {
            for (index, label) in self.labels.enumerated() where index != self.current {
                label.alpha = Self.bright
            }
        }
    }

    func scrollViewDidEndDragging(_ scroll: UIScrollView, willDecelerate: Bool) {
        if !willDecelerate { loose = CACurrentMediaTime() + Self.pause }
    }

    func scrollViewDidEndDecelerating(_ scroll: UIScrollView) {
        loose = CACurrentMediaTime() + Self.pause
    }
}

/// Where lyrics are looked for: the higher a source stands, the sooner.
final class LyricsSettingsController: UITableViewController {
    private var order = Preferences.shared.lyricsOrder

    init() { super.init(style: .insetGrouped) }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Тексты песен", "Lyrics")
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "source")
        // The system's own handles to move the rows by.
        tableView.isEditing = true
    }

    /// The first of those that are on.
    private var main: LyricsSource? { Preferences.shared.lyricsAsked.first }

    override func tableView(_ table: UITableView, numberOfRowsInSection: Int) -> Int {
        order.count
    }

    override func tableView(_ table: UITableView, titleForHeaderInSection: Int) -> String? {
        say("Источники", "Sources")
    }

    override func tableView(_ table: UITableView, titleForFooterInSection: Int) -> String? {
        say(
            "Чем выше источник, тем раньше в нём ищут. Если нашёлся только обычный текст, в источниках ниже ещё ищется текст с таймингом. У Genius тайминга не бывает: его текст берётся сразу, как дошла очередь.",
            "The higher a source is, the sooner it is asked. When it has only plain lyrics, the sources below are still asked for timed ones. Genius never has timing: its lyrics are taken as soon as its turn comes."
        )
    }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        let cell = table.dequeueReusableCell(withIdentifier: "source", for: place)
        let source = order[place.row]
        cell.selectionStyle = .none
        let control = UISwitch()
        control.isOn = !Preferences.shared.lyricsOff.contains(source)
        control.accessibilityLabel = source.name
        control.addAction(
            UIAction { [weak self, weak control] _ in
                if control?.isOn == true {
                    Preferences.shared.lyricsOff.remove(source)
                } else {
                    Preferences.shared.lyricsOff.insert(source)
                }
                self?.showMain()
            }, for: .valueChanged)
        cell.editingAccessoryView = control
        dress(cell, source)
        return cell
    }

    private func dress(_ cell: UITableViewCell, _ source: LyricsSource) {
        var content = cell.defaultContentConfiguration()
        content.text = source.name
        content.secondaryText = source == main ? say("Основной", "Main") : nil
        content.secondaryTextProperties.color = .secondaryLabel
        let off = Preferences.shared.lyricsOff.contains(source)
        content.textProperties.color = off ? .secondaryLabel : .label
        cell.contentConfiguration = content
    }

    private func showMain() {
        // Only the words change: the switches keep their cells.
        for cell in tableView.visibleCells {
            if let place = tableView.indexPath(for: cell) { dress(cell, order[place.row]) }
        }
    }

    override func tableView(_ table: UITableView, canMoveRowAt: IndexPath) -> Bool { true }

    override func tableView(
        _ table: UITableView, moveRowAt from: IndexPath, to: IndexPath
    ) {
        order.insert(order.remove(at: from.row), at: to.row)
        Preferences.shared.lyricsOrder = order
        DispatchQueue.main.async { [weak self] in self?.showMain() }
    }

    override func tableView(
        _ table: UITableView, editingStyleForRowAt: IndexPath
    ) -> UITableViewCell.EditingStyle { .none }

    override func tableView(
        _ table: UITableView, shouldIndentWhileEditingRowAt: IndexPath
    ) -> Bool { false }
}
