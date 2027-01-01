// SPDX-License-Identifier: GPL-3.0-only
import CoreImage.CIFilterBuiltins
import UIKit

/// Signing in with a login and a password, or through VK's application. What
/// is typed goes to the Rust side and is forgotten here.
final class SignInController: UIViewController, UITextFieldDelegate {
    private let notice: String?
    private let glow = GlowView()
    private let login = UITextField()
    private let password = UITextField()
    private let enter = UIButton(configuration: .prominentGlass())
    private let status = UILabel()
    private var running: SignIn?
    private var number = 0

    init(notice: String?) {
        self.notice = notice
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground

        let name = UILabel()
        name.text = "VK Fast"
        name.font = .systemFont(ofSize: 40, weight: .bold)
        name.textAlignment = .center

        login.placeholder = say("Телефон или почта", "Phone or email")
        login.textContentType = .username
        login.keyboardType = .emailAddress
        login.returnKeyType = .next
        password.placeholder = say("Пароль", "Password")
        password.textContentType = .password
        password.isSecureTextEntry = true
        password.returnKeyType = .go
        for field in [login, password] {
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
            field.delegate = self
            field.addAction(UIAction { [weak self] _ in self?.check() }, for: .editingChanged)
        }

        enter.configuration?.title = say("Войти", "Sign in")
        enter.configuration?.buttonSize = .large
        enter.addAction(UIAction { [weak self] _ in self?.signIn() }, for: .primaryActionTriggered)
        let approve = UIButton(configuration: .glass())
        approve.configuration?.title = say("Через приложение VK", "With the VK app")
        approve.configuration?.image = UIImage(systemName: "qrcode")
        approve.configuration?.imagePadding = 8
        approve.configuration?.buttonSize = .large
        approve.addAction(
            UIAction { [weak self] _ in self?.openApproval() }, for: .primaryActionTriggered)

        status.font = .preferredFont(forTextStyle: .footnote)
        status.textColor = .secondaryLabel
        status.textAlignment = .center
        status.numberOfLines = 0
        status.text = notice

        let stack = UIStackView(arrangedSubviews: [
            name, boxed(login), boxed(password), enter, approve, status,
        ])
        stack.axis = .vertical
        stack.spacing = 12
        stack.setCustomSpacing(32, after: name)
        stack.setCustomSpacing(20, after: stack.arrangedSubviews[2])
        view.add(glow, stack)
        glow.fill(view)
        let centred = stack.centerYAnchor.constraint(equalTo: view.safeAreaLayoutGuide.centerYAnchor)
        centred.priority = .defaultHigh
        let wide = stack.widthAnchor.constraint(equalToConstant: 420)
        wide.priority = .defaultHigh
        NSLayoutConstraint.activate([
            centred, wide,
            stack.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            stack.leadingAnchor.constraint(
                greaterThanOrEqualTo: view.leadingAnchor, constant: 24),
            stack.bottomAnchor.constraint(
                lessThanOrEqualTo: view.keyboardLayoutGuide.topAnchor, constant: -16),
        ])
        let tap = UITapGestureRecognizer(target: self, action: #selector(putKeyboardAway))
        tap.cancelsTouchesInView = false
        view.addGestureRecognizer(tap)
        check()
    }

    private func boxed(_ field: UITextField) -> UIView {
        let glass = Glass(interactive: true)
        glass.contentView.add(field)
        NSLayoutConstraint.activate([
            field.leadingAnchor.constraint(equalTo: glass.contentView.leadingAnchor, constant: 20),
            field.trailingAnchor.constraint(
                equalTo: glass.contentView.trailingAnchor, constant: -20),
            field.topAnchor.constraint(equalTo: glass.contentView.topAnchor),
            field.bottomAnchor.constraint(equalTo: glass.contentView.bottomAnchor),
            field.heightAnchor.constraint(equalToConstant: 52),
        ])
        return glass
    }

    @objc private func putKeyboardAway() { view.endEditing(true) }

    private func check() {
        enter.isEnabled =
            running == nil && !(login.text ?? "").isEmpty && !(password.text ?? "").isEmpty
    }

    func textFieldShouldReturn(_ field: UITextField) -> Bool {
        if field === login { password.becomeFirstResponder() } else if enter.isEnabled { signIn() }
        return true
    }

    /// Events of an attempt given up come too late to matter.
    private func hearing() -> SignInHearing {
        number += 1
        let mine = number
        return SignInHearing { [weak self] event in
            guard let self, self.number == mine else { return }
            self.hear(event)
        }
    }

    private func signIn() {
        view.endEditing(true)
        running?.cancel()
        enter.configuration?.showsActivityIndicator = true
        running = Store.shared.core.signInWithPassword(
            login: login.text ?? "", password: password.text ?? "", events: hearing())
        check()
    }

    private func stop(_ text: String?) {
        number += 1
        running?.cancel()
        running = nil
        enter.configuration?.showsActivityIndicator = false
        status.text = text
        check()
    }

    private func hear(_ event: SignInEvent) {
        switch event {
        case .progress(let text):
            status.text = text
            (presentedViewController as? ApprovalController)?.say(text)
        case .approval(let address):
            (presentedViewController as? ApprovalController)?.show(address)
        case .code(let hint, let sms): askCode(hint, sms: sms)
        case .refused(let text): askCode(text, sms: false)
        case .done(let account):
            password.text = nil
            number += 1
            running = nil
            dismiss(animated: true)
            Store.shared.signedIn(account)
        case .failed(let text):
            dismiss(animated: true)
            stop(text)
        }
    }

    private func askCode(_ hint: String, sms: Bool) {
        let alert = UIAlertController(
            title: say("Код подтверждения", "Confirmation code"), message: hint,
            preferredStyle: .alert)
        alert.addTextField { field in
            field.textContentType = .oneTimeCode
            field.keyboardType = .numberPad
        }
        alert.addAction(
            UIAlertAction(title: say("Отмена", "Cancel"), style: .cancel) { [weak self] _ in
                self?.stop(nil)
            })
        if sms {
            alert.addAction(
                UIAlertAction(title: say("Прислать SMS", "Send an SMS"), style: .default) {
                    [weak self] _ in
                    self?.running?.requestSms()
                    self?.askCode(
                        say("Введите код из SMS", "Enter the code from the SMS"), sms: false)
                })
        }
        let submit = UIAlertAction(title: say("Готово", "Done"), style: .default) {
            [weak self, weak alert] _ in
            self?.running?.submitCode(code: alert?.textFields?.first?.text ?? "")
        }
        alert.addAction(submit)
        alert.preferredAction = submit
        let show = { [weak self] in self?.present(alert, animated: true) ?? () }
        if presentedViewController != nil {
            dismiss(animated: true, completion: show)
        } else {
            show()
        }
    }

    private func openApproval() {
        view.endEditing(true)
        stop(nil)
        let sheet = ApprovalController { [weak self] in self?.stop(nil) }
        sheet.sheetPresentationController?.detents = [.medium(), .large()]
        sheet.sheetPresentationController?.prefersGrabberVisible = true
        present(sheet, animated: true)
        running = Store.shared.core.signInWithApproval(events: hearing())
        check()
    }
}

enum SignInEvent: Sendable {
    case approval(String)
    case code(String, sms: Bool)
    case refused(String)
    case progress(String)
    case done(Account)
    case failed(String)
}

/// Brings the events of a sign-in to the main thread.
private final class SignInHearing: SignInEvents {
    private let hear: @MainActor @Sendable (SignInEvent) -> Void

    init(_ hear: @escaping @MainActor @Sendable (SignInEvent) -> Void) { self.hear = hear }

    private func tell(_ event: SignInEvent) {
        DispatchQueue.main.async { [hear] in hear(event) }
    }

    func approvalReady(address: String, seconds: UInt64) { tell(.approval(address)) }
    func codeNeeded(hint: String, canRequestSms: Bool) { tell(.code(hint, sms: canRequestSms)) }
    func codeRefused(text: String) { tell(.refused(text)) }
    func progress(text: String) { tell(.progress(text)) }
    func signedIn(account: Account) { tell(.done(account)) }
    func failed(text: String) { tell(.failed(text)) }
}

/// The code VK's application approves: opened in it on this phone, or read
/// by the camera of another one.
private final class ApprovalController: UIViewController {
    private let picture = UIImageView()
    private let wait = UIActivityIndicatorView(style: .large)
    private let hint = UILabel()
    private let open = UIButton(configuration: .prominentGlass())
    private let closed: () -> Void
    private var address: URL?

    init(closed: @escaping () -> Void) {
        self.closed = closed
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        picture.layer.magnificationFilter = .nearest
        picture.layer.cornerRadius = 16
        picture.clipsToBounds = true
        hint.text = VKFast.say(
            "Откройте в приложении VK или отсканируйте камерой другого телефона",
            "Open it in the VK app or scan it with another phone")
        hint.font = .preferredFont(forTextStyle: .subheadline)
        hint.textColor = .secondaryLabel
        hint.textAlignment = .center
        hint.numberOfLines = 0
        open.configuration?.title = VKFast.say("Открыть в VK", "Open in VK")
        open.configuration?.buttonSize = .large
        open.isEnabled = false
        open.addAction(
            UIAction { [weak self] _ in
                if let address = self?.address { UIApplication.shared.open(address) }
            }, for: .primaryActionTriggered)
        let stack = UIStackView(arrangedSubviews: [picture, hint, open])
        stack.axis = .vertical
        stack.alignment = .center
        stack.spacing = 20
        view.add(stack, wait)
        wait.startAnimating()
        NSLayoutConstraint.activate([
            picture.widthAnchor.constraint(equalToConstant: 220),
            picture.heightAnchor.constraint(equalToConstant: 220),
            wait.centerXAnchor.constraint(equalTo: picture.centerXAnchor),
            wait.centerYAnchor.constraint(equalTo: picture.centerYAnchor),
            stack.topAnchor.constraint(
                equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 36),
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 32),
            stack.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -32),
        ])
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isBeingDismissed { closed() }
    }

    func say(_ text: String) { hint.text = text }

    func show(_ text: String) {
        address = URL(string: text)
        let code = CIFilter.qrCodeGenerator()
        code.message = Data(text.utf8)
        guard let small = code.outputImage else { return }
        let large = small.transformed(by: .init(scaleX: 8, y: 8))
        guard let drawn = CIContext().createCGImage(large, from: large.extent) else { return }
        picture.image = UIImage(cgImage: drawn)
        wait.stopAnimating()
        open.isEnabled = address?.scheme == "https"
    }
}
