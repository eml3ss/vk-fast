// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// What plays next, in the player itself.
final class QueuePane: UIView, UITableViewDelegate {
    weak var host: UIViewController?
    let table = UITableView(frame: .zero, style: .plain)
    /// Hidden, it does not follow the queue.
    var active = false {
        didSet {
            guard active, !oldValue else { return }
            show(animated: false)
            table.contentOffset = .zero
        }
    }

    private let count = UILabel()
    private let frameView = UIView()
    private let fade = CAGradientLayer()
    private var coming: [Upcoming] = []
    private var places: [String: Int] = [:]
    private lazy var rows = makeRows()

    init() {
        super.init(frame: .zero)
        let name = UILabel()
        name.text = say("Далее", "Up next")
        name.font = .rounded(19, .bold, style: .title3)
        count.font = .rounded(13, .regular, style: .footnote)
        count.textColor = .secondaryLabel
        table.backgroundColor = .clear
        table.separatorStyle = .none
        table.rowHeight = SongCell.height
        table.showsVerticalScrollIndicator = false
        table.contentInset.bottom = 24
        table.contentInsetAdjustmentBehavior = .never
        table.register(SongCell.self, forCellReuseIdentifier: "song")
        table.delegate = self
        // The rows melt away at the edges instead of being cut.
        fade.colors = [UIColor.clear, .black, .black, .clear].map(\.cgColor)
        frameView.layer.mask = fade
        frameView.add(table)
        table.fill(frameView)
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
        let tall = max(frameView.bounds.height, 1)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        fade.frame = frameView.bounds
        fade.locations = [0, NSNumber(value: 8 / tall), NSNumber(value: 1 - 44 / tall), 1]
        CATransaction.commit()
    }

    /// At its start a swipe down is for the player.
    var atTop: Bool { table.contentOffset.y <= 0 }

    private func makeRows() -> UITableViewDiffableDataSource<Int, String> {
        let source = UITableViewDiffableDataSource<Int, String>(tableView: table) {
            [weak self] table, place, key in
            let cell = table.dequeueReusableCell(withIdentifier: "song", for: place) as! SongCell
            if let self, let index = self.places[key] {
                cell.show(self.coming[index].song, menu: self.menu(key), playable: false)
            }
            return cell
        }
        source.defaultRowAnimation = .fade
        return source
    }

    /// Made when it is opened: the rows move up as the music goes on.
    private func menu(_ key: String) -> UIMenu {
        UIMenu(children: [
            UIDeferredMenuElement.uncached { [weak self] done in
                guard let self, let index = self.places[key] else { return done([]) }
                let next = self.coming[index]
                done(
                    Store.shared.menu(
                        for: next.song, queued: index, added: next.added, over: self.host
                    ).children)
            }
        ])
    }

    func show(animated: Bool = true) {
        guard active else { return }
        let new = Store.shared.core.upcoming(limit: 5000)
        let endless = Store.shared.now.endless
        // A mix goes on without an end: there is no number to tell.
        count.text =
            new.isEmpty
            ? say("Дальше пусто", "Nothing is next")
            : endless ? say("Микс без конца", "Endless mix") : Look.tracks(new.count)
        guard new != coming || rows.snapshot().numberOfSections == 0 else { return }
        // The same song may come more than once: counted from the end, where
        // nothing changes as the first ones play.
        var seen: [String: Int] = [:]
        var names: [String] = []
        for next in new.reversed() {
            let name = next.added.map { "\(next.song.id)+\($0)" } ?? next.song.id
            seen[name, default: 0] += 1
            names.append("\(name)#\(seen[name]!)")
        }
        names.reverse()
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

    func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        table.deselectRow(at: place, animated: true)
        buzz(.medium)
        Store.shared.core.jump(index: UInt32(place.row))
    }

    func tableView(
        _ table: UITableView, trailingSwipeActionsConfigurationForRowAt place: IndexPath
    ) -> UISwipeActionsConfiguration? {
        guard coming.indices.contains(place.row), let added = coming[place.row].added else {
            return nil
        }
        let remove = UIContextualAction(
            style: .destructive, title: say("Убрать", "Remove")
        ) { _, _, done in
            Store.shared.core.removeUpcoming(added: added)
            done(true)
        }
        return UISwipeActionsConfiguration(actions: [remove])
    }
}
