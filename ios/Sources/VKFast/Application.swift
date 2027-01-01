// SPDX-License-Identifier: GPL-3.0-only
import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?
    ) -> Bool {
        SystemControls.shared.start()
        return true
    }

    func application(
        _ application: UIApplication, configurationForConnecting session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let scene = UISceneConfiguration(name: nil, sessionRole: session.role)
        scene.delegateClass = SceneDelegate.self
        return scene
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene, willConnectTo session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.tintColor = Look.accent
        window.overrideUserInterfaceStyle = Preferences.shared.look
        window.traitOverrides.accent = Preferences.shared.accent
        UISwitch.appearance().onTintColor = Look.accent
        Preferences.shared.apply()
        window.rootViewController = LaunchController()
        window.makeKeyAndVisible()
        self.window = window
        NotificationCenter.default.addObserver(
            forName: .accountChanged, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.showAccount() }
        }
        // The system may close the scene and open it again over the music.
        if case .restoring = Store.shared.account {
            Store.shared.restore()
        } else {
            showAccount()
        }
    }

    /// The sign-in, or the music of whoever is signed in.
    private func showAccount() {
        guard let window else { return }
        let next: UIViewController =
            switch Store.shared.account {
            case .restoring: LaunchController()
            case .locked(let text): LaunchController(problem: text)
            case .signedOut(let text): UINavigationController(
                rootViewController: SignInController(notice: text))
            case .signedIn: Shell()
            }
        window.rootViewController?.dismiss(animated: false)
        window.rootViewController = next
        UIView.transition(
            with: window, duration: 0.3, options: [.transitionCrossDissolve, .allowUserInteraction],
            animations: nil)
    }
}

/// While the saved sign-in is read, or why it was not.
final class LaunchController: UIViewController {
    private let problem: String?

    init(problem: String? = nil) {
        self.problem = problem
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        guard let problem else { return }
        var content = UIContentUnavailableConfiguration.empty()
        content.image = UIImage(systemName: "lock")
        content.text = problem
        content.button = .prominentGlass()
        content.button.title = say("Повторить", "Try again")
        content.buttonProperties.primaryAction = UIAction { _ in Store.shared.restore() }
        contentUnavailableConfiguration = content
    }
}
