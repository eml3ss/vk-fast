// SPDX-License-Identifier: GPL-3.0-only
import UIKit

extension Notification.Name {
    /// `Store.now` says something else.
    static let playbackChanged = Notification.Name("playbackChanged")
    /// An opened page has more songs; its id is the object.
    static let pageChanged = Notification.Name("pageChanged")
    /// `Store.shelves` came anew, or did not.
    static let shelvesChanged = Notification.Name("shelvesChanged")
    static let accountChanged = Notification.Name("accountChanged")
}

/// The interface is Russian for a Russian phone and English for any other,
/// unless another language is chosen for the application itself.
let isRussian = Bundle.main.preferredLocalizations.first?.hasPrefix("ru") ?? false

func say(_ russian: String, _ english: String) -> String { isRussian ? russian : english }

enum AccountState {
    case restoring
    case locked(String)
    /// With the reason, when VK ended the sign-in.
    case signedOut(String?)
    case signedIn(Account)
}

/// The one way to the Rust side, and what plays as the screens show it.
@MainActor
final class Store {
    static let shared = Store()

    let core: VkFast
    private(set) var now: Now
    private(set) var account = AccountState.restoring {
        didSet { NotificationCenter.default.post(name: .accountChanged, object: nil) }
    }
    /// The id of the card whose music is being loaded to start.
    private(set) var starting: String?
    private var startNumber = 0

    private init() {
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0"
        let hearing = Hearing()
        core = VkFast(version: version, languageCode: isRussian ? "ru" : "en", events: hearing)
        now = core.now()
    }

    func restore() {
        account = .restoring
        Task {
            do {
                if let found = try await core.restore() {
                    signedIn(found)
                } else {
                    account = .signedOut(nil)
                }
            } catch Failure.Locked(let text) {
                account = .locked(text)
            } catch {
                account = .signedOut(error.text)
            }
        }
    }

    func signedIn(_ found: Account) {
        account = .signedIn(found)
        if let saved = UserDefaults.standard.dictionary(forKey: mixKey(found)),
            let picks = saved["picks"] as? [[String]]
        {
            take(
                mixId: saved["mix"] as? String ?? "",
                picks.filter { $0.count == 3 }.map {
                    MixPick(category: $0[0], option: $0[1], title: $0[2])
                })
        }
    }

    // MARK: The listener's playlists, albums and artists

    private(set) var shelves: Shelves?
    private(set) var shelvesProblem: String?
    private var shelvesLoading = false

    /// With a `controller`, it is told what went wrong.
    func loadShelves(over controller: UIViewController?) {
        guard !shelvesLoading, case .signedIn(let account) = account else { return }
        shelvesLoading = true
        shelvesProblem = nil
        Task { [weak controller] in
            defer { shelvesLoading = false }
            do {
                let found = try await core.shelves()
                guard case .signedIn(let same) = self.account, same.id == account.id else {
                    return
                }
                shelves = found
            } catch {
                if case Failure.SignedOut = error { return report(error, over: controller) }
                shelvesProblem = error.text
                if controller != nil, shelves != nil { report(error, over: controller) }
            }
            NotificationCenter.default.post(name: .shelvesChanged, object: nil)
        }
    }

    // MARK: The listener's own mix

    /// What was chosen for it, in VK's words.
    private(set) var mixPicks: [MixPick] = []

    private func mixKey(_ account: Account) -> String { "mix-\(account.id)" }

    private func take(mixId: String, _ picks: [MixPick]) {
        mixPicks = picks
        core.setMixChoices(mixId: mixId, picks: picks)
        NotificationCenter.default.post(name: .playbackChanged, object: nil)
    }

    /// Keeps the choices, and starts a playing mix over with them.
    func tuneMix(mixId: String, _ picks: [MixPick], over controller: UIViewController?) {
        guard case .signedIn(let account) = account else { return }
        let plays = now.from == Source.own.id && now.status == .playing
        take(mixId: mixId, picks)
        if picks.isEmpty {
            UserDefaults.standard.removeObject(forKey: mixKey(account))
        } else {
            UserDefaults.standard.set(
                ["mix": mixId, "picks": picks.map { [$0.category, $0.option, $0.title] }],
                forKey: mixKey(account))
        }
        if plays {
            start(Source.own.id, over: controller) { try await $0.playMix(id: Source.own.id) }
        }
    }

    func signOut(because text: String? = nil) {
        core.signOut()
        mixPicks = []
        shelves = nil
        refresh()
        account = .signedOut(text)
    }

    /// Shows what went wrong; the end of the sign-in leads to signing in.
    func report(_ error: Error, over controller: UIViewController?) {
        if case Failure.SignedOut(let text) = error {
            signOut(because: text)
            return
        }
        guard let controller, controller.viewIfLoaded?.window != nil else { return }
        let alert = UIAlertController(
            title: say("Не получилось", "That did not work"), message: error.text,
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        (controller.presentedViewController ?? controller).present(alert, animated: true)
    }

    fileprivate func refresh() {
        now = core.now()
        NotificationCenter.default.post(name: .playbackChanged, object: nil)
    }

    /// A card's play button: pauses or resumes what it plays, or starts it.
    func play(_ source: Source, over controller: UIViewController?) {
        if now.from == source.id, now.song != nil, starting == nil {
            toggle()
            return
        }
        start(source.id, over: controller) { core in
            switch source {
            case .mix(let id): try await core.playMix(id: id)
            case .page(let id): try await core.playPage(id: id, shuffle: false)
            }
        }
    }

    /// Pauses or goes on, with the sound taken back from whoever had it.
    func toggle() {
        if now.status != .playing { SystemControls.shared.activate() }
        core.toggle()
    }

    /// Plays a playlist from one of its songs. The song that plays already is
    /// paused, wherever it was started.
    func play(_ song: Song, of page: String, over controller: UIViewController?) {
        guard !song.unavailable else { return }
        if now.song?.id == song.id, starting == nil {
            toggle()
            return
        }
        start(page, over: controller) { try await $0.playPageFrom(id: page, song: song.id) }
    }

    func shuffle(page id: String, over controller: UIViewController?) {
        start(id, over: controller) { try await $0.playPage(id: id, shuffle: true) }
    }

    private func start(
        _ id: String, over controller: UIViewController?,
        _ load: @escaping (VkFast) async throws -> Void
    ) {
        SystemControls.shared.activate()
        startNumber += 1
        let number = startNumber
        starting = id
        refresh()
        Task { [weak controller] in
            var problem: Error?
            do { try await load(core) } catch { problem = error }
            guard number == startNumber else { return }
            starting = nil
            refresh()
            if let problem { report(problem, over: controller) }
        }
    }

    func toggleLike(over controller: UIViewController?) {
        Task { [weak controller] in
            do { try await core.toggleLike() } catch { report(error, over: controller) }
        }
    }
}

extension Store {
    /// What can be done with a song of an opened page.
    func menu(for song: Song, at index: Int, of page: String, over controller: UIViewController?)
        -> UIMenu
    {
        let place = UInt32(index)
        return UIMenu(children: [
            UIAction(
                title: say("Играть следующим", "Play next"),
                image: UIImage(systemName: "text.line.first.and.arrowtriangle.forward"),
                attributes: song.unavailable ? .disabled : []
            ) { _ in self.core.playNext(id: page, index: place) },
            UIAction(
                title: say("В конец очереди", "Add to queue"),
                image: UIImage(systemName: "text.line.last.and.arrowtriangle.forward"),
                attributes: song.unavailable ? .disabled : []
            ) { _ in self.core.playLast(id: page, index: place) },
            UIAction(
                title: song.liked
                    ? say("Убрать из библиотеки", "Remove from library")
                    : say("В библиотеку", "Add to library"),
                image: UIImage(systemName: song.liked ? "heart.slash" : "heart")
            ) { [weak controller] _ in
                Task {
                    do {
                        try await self.core.toggleLikeOn(id: page, index: place)
                        NotificationCenter.default.post(name: .pageChanged, object: page)
                    } catch { self.report(error, over: controller) }
                }
            },
        ])
    }
}

extension Store {
    /// The same for a song of the queue: the playing one without an `index`.
    func menu(
        for song: Song, queued index: Int?, added: UInt64?, over controller: UIViewController?
    ) -> UIMenu {
        let place = index.map(UInt32.init)
        var actions = [
            UIAction(
                title: index == nil
                    ? say("Сыграть ещё раз", "Play again") : say("Играть следующим", "Play next"),
                image: UIImage(systemName: "text.line.first.and.arrowtriangle.forward")
            ) { _ in self.core.queueNext(index: place) },
            UIAction(
                title: say("В конец очереди", "Add to queue"),
                image: UIImage(systemName: "text.line.last.and.arrowtriangle.forward")
            ) { _ in self.core.queueLast(index: place) },
            UIAction(
                title: song.liked
                    ? say("Убрать из библиотеки", "Remove from library")
                    : say("В библиотеку", "Add to library"),
                image: UIImage(systemName: song.liked ? "heart.slash" : "heart")
            ) { [weak controller] _ in
                guard let place else { return self.toggleLike(over: controller) }
                Task {
                    do { try await self.core.toggleLikeQueued(index: place) } catch {
                        self.report(error, over: controller)
                    }
                }
            },
        ]
        if let added {
            actions.append(
                UIAction(
                    title: say("Убрать из очереди", "Remove from queue"),
                    image: UIImage(systemName: "minus.circle"), attributes: .destructive
                ) { _ in self.core.removeUpcoming(added: added) })
        }
        return UIMenu(children: actions)
    }
}

/// What a card plays.
enum Source {
    case mix(String)
    case page(String)

    /// The listener's own mix.
    static let own = Source.mix("mix")

    var id: String {
        switch self {
        case .mix(let id), .page(let id): id
        }
    }
}

extension Error {
    var text: String {
        switch self as? Failure {
        case .SignedOut(let text), .Locked(let text), .Other(let text, _): text
        case nil: localizedDescription
        }
    }
}

/// Hears the Rust side, which calls from its own threads.
private final class Hearing: Events {
    func playbackChanged() {
        DispatchQueue.main.async { Store.shared.refresh() }
    }

    func pageChanged(id: String) {
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: .pageChanged, object: id)
        }
    }

    func signedOut(text: String) {
        DispatchQueue.main.async { Store.shared.signOut(because: text) }
    }
}
