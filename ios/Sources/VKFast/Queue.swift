// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What plays next, in the player itself.
final class QueuePane: UIView, UICollectionViewDelegate, UIGestureRecognizerDelegate {
    weak var host: UIViewController?
    private let lines = UICollectionViewFlowLayout()
    private(set) lazy var list = UICollectionView(frame: .zero, collectionViewLayout: lines)
    /// Hidden, it does not follow the queue.
    var active = false {
        didSet {
            guard active != oldValue else { return }
            drop()
            guard active else { return }
            show(animated: false)
            list.contentOffset = .zero
        }
    }

    private let count = UILabel()
    private let frameView = UIView()
    private let fade = CAGradientLayer()
    private var coming: [Upcoming] = []
    private var places: [String: Int] = [:]
    private lazy var rows = makeRows()
    private let grab = UILongPressGestureRecognizer()
    /// The song under the finger.
    private var held: Held?

    init() {
        super.init(frame: .zero)
        let name = UILabel()
        name.text = say("Далее", "Up next")
        name.font = .rounded(19, .bold, style: .title3)
        count.font = .rounded(13, .regular, style: .footnote)
        count.textColor = .secondaryLabel
        lines.minimumLineSpacing = 0
        list.backgroundColor = .clear
        list.showsVerticalScrollIndicator = false
        list.alwaysBounceVertical = true
        list.contentInset.bottom = 24
        list.contentInsetAdjustmentBehavior = .never
        list.delegate = self
        // The handle takes its song at once.
        grab.minimumPressDuration = 0
        grab.delegate = self
        grab.addTarget(self, action: #selector(grabbed))
        list.addGestureRecognizer(grab)
        list.panGestureRecognizer.require(toFail: grab)
        // The rows melt away at the edges instead of being cut.
        fade.colors = [UIColor.clear, .black, .black, .clear].map(\.cgColor)
        frameView.layer.mask = fade
        frameView.add(list)
        list.fill(frameView)
        add(name, count, frameView)
        NSLayoutConstraint.activate([
            name.topAnchor.constraint(equalTo: topAnchor),
            name.leadingAnchor.constraint(equalTo: leadingAnchor, constant: Look.margin),
            count.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 1),
            count.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            frameView.topAnchor.constraint(equalTo: count.bottomAnchor, constant: 4),
            frameView.leadingAnchor.constraint(equalTo: leadingAnchor),
            frameView.trailingAnchor.constraint(equalTo: trailingAnchor),
            frameView.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        frameView.layoutIfNeeded()
        let size = CGSize(width: frameView.bounds.width, height: SongCell.height)
        if size.width > 0, lines.itemSize != size { lines.itemSize = size }
        let tall = max(frameView.bounds.height, 1)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        fade.frame = frameView.bounds
        fade.locations = [0, NSNumber(value: 8 / tall), NSNumber(value: 1 - 44 / tall), 1]
        CATransaction.commit()
    }

    /// At its start a swipe down is for the player.
    var atTop: Bool { list.contentOffset.y <= 0 }

    /// Whether the touch is on a row's handle.
    func movesRow(_ touch: UITouch) -> Bool {
        let place = touch.location(in: list)
        return bounds.contains(touch.location(in: self))
            && place.x > list.bounds.width - QueueCell.handle
            && list.indexPathForItem(at: place).map { group($0.item) != nil } == true
    }

    private func group(_ row: Int) -> UInt8? {
        coming.indices.contains(row) ? coming[row].group : nil
    }

    private func makeRows() -> UICollectionViewDiffableDataSource<Int, String> {
        let cell = UICollectionView.CellRegistration<QueueCell, String> {
            [weak self] cell, _, key in
            guard let self, let index = self.places[key] else { return }
            cell.moves = self.group(index) != nil
            cell.face.show(self.coming[index].song, playable: false) { [weak self] in
                // The rows move up as the music goes on.
                guard let self, let index = self.places[key] else { return }
                Store.shared.showActions(.coming(index: UInt32(index)), over: self.host)
            }
        }
        let source = UICollectionViewDiffableDataSource<Int, String>(collectionView: list) {
            list, place, key in
            list.dequeueConfiguredReusableCell(using: cell, for: place, item: key)
        }
        source.reorderingHandlers.canReorderItem = { [weak self] key in
            guard let self, let index = self.places[key] else { return false }
            return self.group(index) != nil
        }
        source.reorderingHandlers.didReorder = { [weak self] change in
            self?.moved(to: change.finalSnapshot.itemIdentifiers)
        }
        return source
    }

    /// The rows stand in a new order: the queue follows.
    private func moved(to order: [String]) {
        guard let held, let to = order.firstIndex(of: held.key) else { return }
        let before = places.sorted { $0.value < $1.value }.map(\.key)
        guard before.indices.contains(to), before[to] != held.key else { return }
        // The music may have gone on while it was held: both are found again.
        let now = Self.names(of: Store.shared.core.upcoming(limit: 5000))
        if let from = now.firstIndex(of: held.key), let goal = now.firstIndex(of: before[to]) {
            Store.shared.core.moveUpcoming(from: UInt32(from), to: UInt32(goal))
        }
        coming = order.compactMap { key in places[key].map { coming[$0] } }
        places = Dictionary(uniqueKeysWithValues: order.enumerated().map { ($1, $0) })
    }

    /// The same song may come more than once: counted from the end, where
    /// nothing changes as the first ones play.
    private static func names(of coming: [Upcoming]) -> [String] {
        var seen: [String: Int] = [:]
        let names = coming.reversed().map { next in
            let name = next.added.map { "\(next.song.id)+\($0)" } ?? next.song.id
            seen[name, default: 0] += 1
            return "\(name)#\(seen[name]!)"
        }
        return names.reversed()
    }

    /// `anyway`: the rows may not stand as the queue does.
    func show(animated: Bool = true, anyway: Bool = false) {
        guard active else { return }
        let new = Store.shared.core.upcoming(limit: 5000)
        let endless = Store.shared.now.endless
        // A mix goes on without an end: there is no number to tell.
        count.text =
            new.isEmpty
            ? say("Дальше пусто", "Nothing is next")
            : endless ? say("Микс без конца", "Endless mix") : Look.tracks(new.count)
        // A song in the hand comes first: the rest is caught up with after it.
        guard held == nil else { return }
        guard anyway || new != coming || rows.snapshot().numberOfSections == 0 else { return }
        let names = Self.names(of: new)
        let changed = names.enumerated().compactMap { index, key in
            places[key].flatMap { coming[$0].song != new[index].song ? key : nil }
        }
        coming = new
        places = Dictionary(uniqueKeysWithValues: names.enumerated().map { ($1, $0) })
        var snapshot = NSDiffableDataSourceSnapshot<Int, String>()
        snapshot.appendSections([0])
        snapshot.appendItems(names)
        snapshot.reconfigureItems(changed)
        rows.apply(snapshot, animatingDifferences: animated && window != nil)
    }

    func collectionView(_ list: UICollectionView, didSelectItemAt place: IndexPath) {
        list.deselectItem(at: place, animated: true)
        buzz(.medium)
        Store.shared.core.jump(index: UInt32(place.item))
    }

    // MARK: Moving a song

    /// The row stays in the list, unseen, and makes the others part; what is
    /// seen is a copy of it, free to go anywhere with the finger.
    private struct Held {
        let key: String
        let cell: UICollectionViewCell
        let picture: UIView
        /// What tells it from the rows under it.
        let tint: UIView
        /// From the finger to the middle of the row.
        let grip: CGVector
        let home: CGPoint
        /// Where it would fall now.
        var row: Int
        var falls = false
    }

    func gestureRecognizer(
        _ gesture: UIGestureRecognizer, shouldReceive touch: UITouch
    ) -> Bool { movesRow(touch) }

    @objc private func grabbed() {
        switch grab.state {
        case .began: lift()
        case .changed: carry()
        case .ended: fall(stay: true)
        default: fall(stay: false)
        }
    }

    private func lift() {
        // One may still be on its way down: caught again, it goes on from
        // where it is seen.
        let last = held.map { ($0.key, $0.picture.layer.presentation() ?? $0.picture.layer) }
        let seen = last.map { ($0, $1.position, $1.affineTransform()) }
        drop()
        list.layoutIfNeeded()
        let finger = grab.location(in: list)
        guard let room = host?.view, let place = list.indexPathForItem(at: finger),
            let key = rows.itemIdentifier(for: place), let index = places[key],
            let cell = list.cellForItem(at: place),
            list.beginInteractiveMovementForItem(at: place)
        else { return }
        let picture = UIView(frame: room.convert(cell.bounds, from: cell))
        picture.isUserInteractionEnabled = false
        let home = picture.center
        // Not a shot of the screen: the row may not have come back to it yet.
        let copy = QueueCell(frame: picture.bounds)
        copy.face.show(coming[index].song, playable: false) {}
        let ground = UIView(frame: picture.bounds.insetBy(dx: 6, dy: 0))
        ground.layer.cornerRadius = 14
        ground.layer.cornerCurve = .continuous
        ground.clipsToBounds = true
        // The rows under it show through, too faint to be read with it.
        let blur = FaintBlur(part: 0.35)
        let tint = UIView()
        tint.backgroundColor = .white.withAlphaComponent(0.12)
        tint.alpha = 0
        for under in [blur, tint] {
            under.frame = ground.bounds
            ground.addSubview(under)
        }
        picture.addSubview(ground)
        picture.addSubview(copy)
        copy.layoutIfNeeded()
        room.addSubview(picture)
        if let seen, seen.0 == key {
            picture.center = seen.1
            picture.transform = seen.2
            tint.alpha = 1
        }
        cell.contentView.alpha = 0
        let middle = list.convert(CGPoint(x: cell.bounds.midX, y: cell.bounds.midY), from: cell)
        held = Held(
            key: key, cell: cell, picture: picture, tint: tint,
            grip: CGVector(dx: middle.x - finger.x, dy: middle.y - finger.y),
            home: home, row: place.item)
        buzz(.medium)
        FullRate.shared.hold(for: 0.5)
        UIView.animate(springDuration: 0.3, bounce: 0.25, options: .allowUserInteraction) {
            picture.center = home
            picture.transform = .init(scaleX: 1.04, y: 1.04)
            tint.alpha = 1
        }
    }

    private func carry() {
        guard let held, !held.falls, let room = host?.view else { return }
        FullRate.shared.hold(for: 0.3)
        let finger = grab.location(in: room)
        held.picture.center = CGPoint(x: finger.x + held.grip.dx, y: finger.y + held.grip.dy)
        // It leans the way it is pulled.
        let aside = (held.picture.center.x - held.home.x) / max(room.bounds.width, 1)
        held.picture.transform = CGAffineTransform(rotationAngle: aside.clamped(-1...1) * 0.12)
            .scaledBy(x: 1.04, y: 1.04)
        // The list only needs to know how high it is.
        list.updateInteractiveMovementTargetPosition(
            CGPoint(x: list.bounds.midX, y: grab.location(in: list).y + held.grip.dy))
    }

    /// `stay`: where it is now; otherwise it goes back.
    private func fall(stay: Bool) {
        guard var held, !held.falls, let room = host?.view else { return }
        held.falls = true
        self.held = held
        stay ? list.endInteractiveMovement() : list.cancelInteractiveMovement()
        let place = list.layoutAttributesForItem(at: IndexPath(item: held.row, section: 0))
        let goal = stay ? place.map { room.convert($0.center, from: list) } : nil
        buzz(.light)
        FullRate.shared.hold(for: 0.7)
        UIView.animate(
            springDuration: 0.4, bounce: 0.18, options: .allowUserInteraction
        ) {
            held.picture.transform = .identity
            held.picture.center = goal ?? held.home
            held.tint.alpha = 0
        } completion: { [weak self] _ in
            if self?.held?.picture === held.picture { self?.drop() }
        }
    }

    /// The row itself is seen again in place of its picture.
    private func drop() {
        guard let held else { return }
        if !held.falls { list.cancelInteractiveMovement() }
        self.held = nil
        held.picture.removeFromSuperview()
        held.cell.contentView.alpha = 1
        show(animated: false, anyway: true)
    }

    /// Among its own only: what was added by hand, or the list.
    func collectionView(
        _ list: UICollectionView,
        targetIndexPathForMoveOfItemFromOriginalIndexPath from: IndexPath,
        atCurrentIndexPath now: IndexPath, toProposedIndexPath to: IndexPath
    ) -> IndexPath {
        guard let own = group(from.item) else { return from }
        let step = to.item < from.item ? -1 : 1
        var row = from.item
        while row != to.item, group(row + step) == own { row += step }
        if let held, !held.falls, held.row != row {
            self.held?.row = row
            UISelectionFeedbackGenerator().selectionChanged()
        }
        return IndexPath(item: row, section: from.section)
    }
}

/// A song of the queue with the handle to move it by.
private final class QueueCell: UICollectionViewCell {
    /// How wide the handle is for the finger, from the row's end.
    static let handle: CGFloat = 50

    let face = SongFace(margin: Look.margin)
    var moves = true { didSet { sign.isHidden = !moves } }
    private let sign = UIImageView(image: UIImage(systemName: "line.3.horizontal"))

    override init(frame: CGRect) {
        super.init(frame: frame)
        sign.tintColor = .tertiaryLabel
        sign.preferredSymbolConfiguration = .init(pointSize: 16)
        contentView.add(face, sign)
        NSLayoutConstraint.activate([
            face.topAnchor.constraint(equalTo: contentView.topAnchor),
            face.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
            face.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
            face.trailingAnchor.constraint(
                equalTo: contentView.trailingAnchor, constant: 6 - Self.handle),
            sign.trailingAnchor.constraint(
                equalTo: contentView.trailingAnchor, constant: -Look.margin),
            sign.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { face.alpha = (isHighlighted ? 0.5 : 1) * face.strength }
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        contentView.alpha = 1
    }
}
