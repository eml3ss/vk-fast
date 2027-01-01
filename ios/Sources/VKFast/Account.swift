// SPDX-License-Identifier: GPL-3.0-only
import UIKit

extension UIViewController {
    /// The listener's photo.
    func accountButton() -> UIBarButtonItem {
        let button = UIButton(type: .custom)
        button.setImage(
            UIImage(
                systemName: "person.crop.circle.fill",
                withConfiguration: UIImage.SymbolConfiguration(pointSize: 30)), for: .normal)
        button.tintColor = .secondaryLabel
        button.clipsToBounds = true
        button.layer.cornerRadius = 18
        button.imageView?.contentMode = .scaleAspectFill
        button.accessibilityLabel = say("Аккаунт", "Account")
        button.widthAnchor.constraint(equalToConstant: 36).isActive = true
        button.heightAnchor.constraint(equalToConstant: 36).isActive = true
        let item = UIBarButtonItem(customView: button)
        guard case .signedIn(let account) = Store.shared.account else { return item }
        button.showsMenuAsPrimaryAction = true
        button.menu = UIMenu(
            title: account.name,
            children: [
                UIAction(
                    title: say("Настройки", "Settings"), image: UIImage(systemName: "gearshape")
                ) { [weak self] _ in
                    self?.present(
                        UINavigationController(rootViewController: SettingsController()),
                        animated: true)
                },
                UIAction(
                    title: say("Выйти", "Sign out"),
                    image: UIImage(systemName: "rectangle.portrait.and.arrow.right"),
                    attributes: .destructive
                ) { [weak self] _ in self?.askToSignOut() }
            ])
        if let address = account.avatarUrl {
            Task { [weak button] in
                if let photo = await Pictures.shared.load(address, side: 36) {
                    button?.setImage(photo, for: .normal)
                }
            }
        }
        return item
    }

    private func askToSignOut() {
        let alert = UIAlertController(
            title: say("Выйти из аккаунта?", "Sign out?"),
            message: say("Музыка остановится.", "The music will stop."), preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: say("Отмена", "Cancel"), style: .cancel))
        alert.addAction(
            UIAlertAction(title: say("Выйти", "Sign out"), style: .destructive) { _ in
                Store.shared.signOut()
            })
        present(alert, animated: true)
    }
}
