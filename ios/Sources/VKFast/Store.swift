// SPDX-License-Identifier: GPL-3.0-only
import UIKit

extension Notification.Name {
    /// `Store.now` says something else.
    static let playbackChanged = Notification.Name("playbackChanged")
    static let accountChanged = Notification.Name("accountChanged")
}

/// The interface is Russian for a Russian phone and English for any other.
let isRussian = Locale.preferredLanguages.first?.hasPrefix("ru") ?? false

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
                    account = .signedIn(found)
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

    func signedIn(_ found: Account) { account = .signedIn(found) }

    func signOut(because text: String? = nil) {
        core.signOut()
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

    func signedOut(text: String) {
        DispatchQueue.main.async { Store.shared.signOut(because: text) }
    }
}
