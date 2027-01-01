// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// A table in the system's own style, filled with ready cells.
class CellsController: UITableViewController {
    struct Part {
        var title: String?
        var note: String?
        var cells: [UITableViewCell]
    }

    var parts: [Part] = []
    /// What a tap on a cell does.
    fileprivate var acts: [UITableViewCell: () -> Void] = [:]

    init() { super.init(style: .insetGrouped) }

    required init?(coder: NSCoder) { fatalError() }

    func cell(_ title: String, _ symbol: String? = nil) -> UITableViewCell {
        let cell = UITableViewCell(style: .default, reuseIdentifier: nil)
        var content = cell.defaultContentConfiguration()
        content.text = title
        content.image = symbol.flatMap { UIImage(systemName: $0) }
        content.imageProperties.tintColor = Look.accent
        content.imageProperties.reservedLayoutSize.width = 28
        cell.contentConfiguration = content
        cell.selectionStyle = .none
        return cell
    }

    func toggle(
        _ title: String, _ symbol: String? = nil, on: Bool, _ change: @escaping (Bool) -> Void
    ) -> UITableViewCell {
        let cell = cell(title, symbol)
        let control = UISwitch()
        control.isOn = on
        control.accessibilityLabel = title
        control.addAction(
            UIAction { [weak control] _ in change(control?.isOn == true) }, for: .valueChanged)
        cell.accessoryView = control
        return cell
    }

    /// One of a few, chosen from the system's menu.
    func choice<Value: Equatable>(
        _ title: String, _ symbol: String? = nil, _ options: [(Value, String)], now: Value,
        _ change: @escaping (Value) -> Void
    ) -> UITableViewCell {
        let cell = cell(title, symbol)
        var look = UIButton.Configuration.plain()
        look.baseForegroundColor = .secondaryLabel
        look.contentInsets = .init(top: 8, leading: 8, bottom: 8, trailing: 0)
        look.indicator = .popup
        let button = UIButton(configuration: look)
        button.showsMenuAsPrimaryAction = true
        button.changesSelectionAsPrimaryAction = true
        button.menu = UIMenu(
            options: .singleSelection,
            children: options.map { value, name in
                UIAction(title: name, state: value == now ? .on : .off) { _ in change(value) }
            })
        pin(button, to: cell)
        return cell
    }

    /// A row that opens a page of its own, with what is chosen there.
    func link(
        _ title: String, _ symbol: String, _ value: String?, _ page: @escaping () -> UIViewController
    ) -> UITableViewCell {
        let cell = cell(title, symbol)
        if var content = cell.contentConfiguration as? UIListContentConfiguration {
            content.secondaryText = value
            content.secondaryTextProperties.color = .secondaryLabel
            content.secondaryTextProperties.font = content.textProperties.font
            content.prefersSideBySideTextAndSecondaryText = true
            cell.contentConfiguration = content
        }
        cell.accessoryType = .disclosureIndicator
        on(cell) { [weak self] in
            self?.navigationController?.pushViewController(page(), animated: true)
        }
        return cell
    }

    func value(_ text: String) -> UILabel {
        let label = UILabel()
        label.text = text
        label.textColor = .secondaryLabel
        label.font = .preferredFont(forTextStyle: .body)
        label.sizeToFit()
        return label
    }

    static func size(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .memory)
    }

    /// An accessory would keep the width of its first words.
    func pin(_ button: UIButton, to cell: UITableViewCell) {
        cell.add(button)
        NSLayoutConstraint.activate([
            button.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -14),
            button.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
        ])
    }

    func on(_ cell: UITableViewCell, _ act: @escaping () -> Void) {
        cell.selectionStyle = .default
        acts[cell] = act
    }

    override func numberOfSections(in table: UITableView) -> Int { parts.count }

    override func tableView(_ table: UITableView, numberOfRowsInSection part: Int) -> Int {
        parts[part].cells.count
    }

    override func tableView(_ table: UITableView, cellForRowAt place: IndexPath) -> UITableViewCell {
        parts[place.section].cells[place.row]
    }

    override func tableView(_ table: UITableView, titleForHeaderInSection part: Int) -> String? {
        parts[part].title
    }

    override func tableView(_ table: UITableView, titleForFooterInSection part: Int) -> String? {
        parts[part].note
    }

    override func tableView(_ table: UITableView, didSelectRowAt place: IndexPath) {
        table.deselectRow(at: place, animated: true)
        acts[parts[place.section].cells[place.row]]?()
    }
}

/// The sections, each with what is chosen in it.
final class SettingsController: CellsController {
    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Настройки", "Settings")
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            systemItem: .done,
            primaryAction: UIAction { [weak self] _ in self?.dismiss(animated: true) })
    }

    override func viewWillAppear(_ animated: Bool) {
        // Before the table lets go of the row that was tapped.
        fill()
        super.viewWillAppear(animated)
    }

    private func fill() {
        acts = [:]
        let chosen = Preferences.shared
        let quality = SoundController.qualities.first { $0.0 == chosen.quality }?.1
        let look = AppearanceController.looks.first { $0.0 == chosen.look }?.1
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""
        let build = Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? ""
        let about = cell(say("Версия", "Version"), "info.circle")
        about.accessoryView = value("\(version) (\(build))")
        parts = [
            Part(cells: [
                link(say("Звук", "Sound"), "waveform", quality) { SoundController() },
                link(
                    say("Тексты песен", "Lyrics"), "quote.bubble",
                    chosen.lyricsAsked.first?.name ?? say("Выключены", "Off")
                ) { LyricsSettingsController() },
            ]),
            Part(cells: [
                link(say("Оформление", "Appearance"), "circle.lefthalf.filled", look) {
                    AppearanceController()
                },
                link(
                    say("Память телефона", "Storage"), "internaldrive",
                    say("до ", "up to ") + Self.size(UInt64(chosen.cacheLimit) * 1024 * 1024)
                ) { StorageController() },
            ]),
            Part(cells: [about]),
        ]
        tableView.reloadData()
    }
}

private final class SoundController: CellsController {
    static let qualities: [(SoundQuality, String)] = [
        (.lossless, say("Без потерь", "Lossless")), (.high, say("Высокое", "High")),
        (.medium, say("Среднее", "Medium")), (.low, say("Низкое", "Low")),
    ]

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Звук", "Sound")
    }

    override func viewWillAppear(_ animated: Bool) {
        fill()
        super.viewWillAppear(animated)
    }

    private func fill() {
        acts = [:]
        let chosen = Preferences.shared
        parts = [
            Part(
                note: note(chosen.quality),
                cells: [
                    choice(
                        say("Качество", "Quality"), "waveform", Self.qualities, now: chosen.quality
                    ) { [weak self] in
                        chosen.quality = $0
                        self?.showNote($0)
                    }
                ]),
            Part(cells: [
                link(
                    say("Эквалайзер", "Equalizer"), "slider.vertical.3",
                    chosen.equalizerOn ? say("Включён", "On") : say("Выключен", "Off")
                ) { EqualizerController() }
            ]),
            Part(
                note: say(
                    "Все треки звучат примерно одинаково громко. Включается со следующего трека.",
                    "Every track plays at about the same loudness. Starts with the next track."),
                cells: [
                    toggle(
                        say("Нормализация громкости", "Volume normalization"),
                        "speaker.wave.2", on: chosen.evenLoudness
                    ) { chosen.evenLoudness = $0 }
                ]),
        ]
        tableView.reloadData()
    }

    private func note(_ quality: SoundQuality) -> String {
        switch quality {
        case .lossless:
            say(
                "FLAC. Треки без него играют в MP3. Трафика уходит в 3–5 раз больше.",
                "FLAC. Tracks without it play as MP3. Uses 3–5 times more data.")
        case .high:
            say(
                "MP3 до 320 кбит/с: лучшее из того, что есть у всех треков.",
                "MP3 up to 320 kbps: the best every track has.")
        case .medium:
            say(
                "AAC 256 кбит/с. Трафика уходит примерно на 20 % меньше, чем в высоком.",
                "AAC 256 kbps. Uses about 20% less data than High.")
        case .low:
            say(
                "AAC 128 кбит/с. Трафика уходит примерно в 2,5 раза меньше, чем в высоком.",
                "AAC 128 kbps. Uses about 2.5 times less data than High.")
        }
    }

    private func showNote(_ quality: SoundQuality) {
        parts[0].note = note(quality)
        // Only the words change: the open menu's button keeps its cell.
        UIView.performWithoutAnimation {
            tableView.beginUpdates()
            if let footer = tableView.footerView(forSection: 0) {
                var content = footer.defaultContentConfiguration()
                content.text = parts[0].note
                footer.contentConfiguration = content
            }
            tableView.endUpdates()
        }
    }
}

private final class AppearanceController: CellsController {
    static let looks: [(UIUserInterfaceStyle, String)] = [
        (.unspecified, say("Как в системе", "System")), (.light, say("Светлая", "Light")),
        (.dark, say("Тёмная", "Dark")),
    ]

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Оформление", "Appearance")
        let chosen = Preferences.shared
        parts = [
            Part(cells: [
                choice(
                    say("Тема", "Theme"), "circle.lefthalf.filled", Self.looks, now: chosen.look
                ) { [weak self] look in
                    chosen.look = look
                    guard let window = self?.view.window else { return }
                    UIView.transition(
                        with: window, duration: 0.3, options: .transitionCrossDissolve
                    ) { window.overrideUserInterfaceStyle = look }
                }
            ])
        ]
    }
}

private final class StorageController: CellsController {
    private lazy var used = cell(say("Занято музыкой", "Used by music"), "internaldrive")
    private lazy var clear = cell(say("Очистить", "Clear"), "trash")

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Память телефона", "Storage")
        let chosen = Preferences.shared
        if var content = clear.contentConfiguration as? UIListContentConfiguration {
            content.textProperties.color = .systemRed
            content.imageProperties.tintColor = .systemRed
            clear.contentConfiguration = content
        }
        on(clear) { [weak self] in self?.askToClear() }
        parts = [
            Part(
                note: say(
                    "Сыгранные треки остаются в телефоне и играют без интернета. Когда место кончается, уходят самые старые.",
                    "Tracks you play stay on the phone and work offline. The oldest go when the room runs out."
                ),
                cells: [
                    used,
                    choice(
                        say("Не больше", "At most"), "gauge.with.dots.needle.50percent",
                        Preferences.cacheLimits.map { ($0, Self.size(UInt64($0) * 1024 * 1024)) },
                        now: chosen.cacheLimit
                    ) { [weak self] in
                        chosen.cacheLimit = $0
                        self?.work { try await $0.applyCacheLimit() }
                    },
                ]),
            Part(cells: [clear]),
        ]
        measure()
    }

    private func measure() {
        Task { [weak self] in
            guard let bytes = try? await Store.shared.core.cacheUsed() else { return }
            self?.used.accessoryView = self?.value(Self.size(bytes))
        }
    }

    private func work(_ act: @escaping (VkFast) async throws -> Void) {
        Task { [weak self] in
            do { try await act(Store.shared.core) } catch {
                Store.shared.report(error, over: self)
            }
            self?.measure()
        }
    }

    private func askToClear() {
        let alert = UIAlertController(
            title: say("Удалить сохранённую музыку?", "Delete saved music?"),
            message: say(
                "Треки снова загрузятся из VK, когда ты их включишь. Библиотека не изменится.",
                "Tracks will load from VK again when you play them. Your library stays as it is."),
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: say("Отмена", "Cancel"), style: .cancel))
        alert.addAction(
            UIAlertAction(title: say("Удалить", "Delete"), style: .destructive) { [weak self] _ in
                self?.work { try await $0.clearCache() }
            })
        present(alert, animated: true)
    }
}

/// Ten bands to move, and ready sets of them.
final class EqualizerController: CellsController {
    private static let most: Float = 12

    private let presets = Store.shared.core.equalizerPresets()
    private var bands: [BandCell] = []
    private let preset = UIButton(configuration: .plain())

    override func viewDidLoad() {
        super.viewDidLoad()
        title = say("Эквалайзер", "Equalizer")
        let chosen = Preferences.shared
        let gains = chosen.gains
        bands = zip(chosen.bands, gains).map { hertz, gain in
            let cell = BandCell(hertz: hertz, most: Self.most)
            cell.show(gain)
            cell.changed = { [weak self] in self?.take() }
            return cell
        }
        let ready = cell(say("Пресет", "Preset"), "music.note.list")
        preset.configuration?.baseForegroundColor = .secondaryLabel
        preset.configuration?.contentInsets = .init(top: 8, leading: 8, bottom: 8, trailing: 0)
        preset.configuration?.indicator = .popup
        preset.showsMenuAsPrimaryAction = true
        pin(preset, to: ready)
        parts = [
            Part(cells: [
                toggle(
                    say("Эквалайзер", "Equalizer"), "slider.vertical.3", on: chosen.equalizerOn
                ) { chosen.equalizerOn = $0 },
                ready,
            ]),
            Part(title: say("Полосы", "Bands"), cells: bands),
        ]
        showPreset(gains)
    }

    private func take() {
        let gains = bands.map(\.gain)
        Preferences.shared.gains = gains
        showPreset(gains)
    }

    private func showPreset(_ gains: [Float]) {
        let now = presets.firstIndex { $0.gains == gains }
        let name = now.map { presets[$0].title } ?? say("Свой", "Custom")
        guard preset.configuration?.title != name else { return }
        preset.configuration?.title = name
        preset.menu = UIMenu(
            options: .singleSelection,
            children: presets.enumerated().map { index, ready in
                UIAction(title: ready.title, state: index == now ? .on : .off) { [weak self] _ in
                    guard let self else { return }
                    for (band, gain) in zip(self.bands, ready.gains) {
                        band.show(gain, animated: true)
                    }
                    self.take()
                }
            })
    }
}

extension Preferences {
    var bands: [Float] { Store.shared.core.equalizerBands() }
}

private final class BandCell: UITableViewCell {
    var changed: (() -> Void)?
    private(set) var gain: Float = 0

    private let slider = UISlider()
    private let value = UILabel()

    init(hertz: Float, most: Float) {
        super.init(style: .default, reuseIdentifier: nil)
        selectionStyle = .none
        let name = UILabel()
        name.text =
            hertz < 1000
            ? "\(Int(hertz)) " + say("Гц", "Hz") : "\(Int(hertz / 1000)) " + say("кГц", "kHz")
        name.font = .monospacedDigitSystemFont(ofSize: 15, weight: .regular)
        value.font = .monospacedDigitSystemFont(ofSize: 15, weight: .regular)
        value.textColor = .secondaryLabel
        value.textAlignment = .right
        slider.minimumValue = -most
        slider.maximumValue = most
        slider.accessibilityLabel = name.text
        slider.addAction(UIAction { [weak self] _ in self?.moved() }, for: .valueChanged)
        slider.addAction(
            UIAction { [weak self] _ in
                // On the step it stands for, once the finger is off.
                if let self { self.slider.setValue(self.gain, animated: true) }
            }, for: [.touchUpInside, .touchUpOutside, .touchCancel])
        contentView.add(name, slider, value)
        NSLayoutConstraint.activate([
            contentView.heightAnchor.constraint(greaterThanOrEqualToConstant: 48),
            name.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
            name.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            name.widthAnchor.constraint(equalToConstant: 62),
            slider.leadingAnchor.constraint(equalTo: name.trailingAnchor, constant: 8),
            slider.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            slider.trailingAnchor.constraint(equalTo: value.leadingAnchor, constant: -8),
            value.widthAnchor.constraint(equalToConstant: 48),
            value.centerYAnchor.constraint(equalTo: contentView.centerYAnchor),
            value.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ new: Float, animated: Bool = false) {
        gain = new
        slider.setValue(new, animated: animated)
        value.text = new == 0 ? "0" : String(format: "%+.1f", new)
    }

    private func moved() {
        // Half a decibel at a time.
        let new = (slider.value * 2).rounded() / 2
        guard new != gain else { return }
        // The middle is felt.
        if new == 0 { UISelectionFeedbackGenerator().selectionChanged() }
        gain = new
        value.text = new == 0 ? "0" : String(format: "%+.1f", new)
        changed?()
    }
}
