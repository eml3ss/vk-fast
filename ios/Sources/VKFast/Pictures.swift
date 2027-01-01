// SPDX-License-Identifier: GPL-3.0-only
import ImageIO
import UIKit

/// Covers and photos: from memory, from the phone or from VK, made as small
/// as they are shown before they reach the screen.
@MainActor
final class Pictures {
    static let shared = Pictures()

    private let memory = NSCache<NSString, UIImage>()
    private let session: URLSession
    private var loading: [String: Task<UIImage?, Never>] = [:]

    private init() {
        memory.totalCostLimit = 96 * 1024 * 1024
        let settings = URLSessionConfiguration.default
        settings.urlCache = URLCache(
            memoryCapacity: 4 * 1024 * 1024, diskCapacity: 256 * 1024 * 1024)
        settings.requestCachePolicy = .returnCacheDataElseLoad
        // Pictures are public: nothing of the account goes with them.
        settings.httpShouldSetCookies = false
        settings.httpCookieAcceptPolicy = .never
        settings.httpMaximumConnectionsPerHost = 6
        session = URLSession(configuration: settings)
    }

    func ready(_ address: String, side: CGFloat) -> UIImage? {
        memory.object(forKey: key(address, side) as NSString)
    }

    private func key(_ address: String, _ side: CGFloat) -> String { "\(Int(side))|\(address)" }

    /// `side`: the longer one it is shown at, in points.
    func load(_ address: String, side: CGFloat) async -> UIImage? {
        if let ready = ready(address, side: side) { return ready }
        let key = key(address, side)
        if let running = loading[key] { return await running.value }
        guard let url = URL(string: address), url.scheme == "https" else { return nil }
        let pixels = side * UITraitCollection.current.displayScale.clamped(2...3)
        let session = session
        let task = Task.detached(priority: .userInitiated) { () -> UIImage? in
            guard let (data, answer) = try? await session.data(from: url),
                (answer as? HTTPURLResponse)?.statusCode == 200
            else { return nil }
            return Self.small(data, pixels: pixels)
        }
        loading[key] = task
        let image = await task.value
        loading[key] = nil
        if let image {
            let cost = Int(image.size.width * image.size.height * 4)
            memory.setObject(image, forKey: key as NSString, cost: cost)
        }
        return image
    }

    nonisolated private static func small(_ data: Data, pixels: CGFloat) -> UIImage? {
        let plain = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(data as CFData, plain) else { return nil }
        let options =
            [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: pixels,
            ] as CFDictionary
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options).map(UIImage.init(cgImage:))
    }
}

extension Comparable {
    func clamped(_ range: ClosedRange<Self>) -> Self {
        min(max(self, range.lowerBound), range.upperBound)
    }
}

/// A picture by its address, over a quiet note until it is there.
final class Picture: UIImageView {
    private var task: Task<Void, Never>?
    private(set) var address: String?
    private let side: CGFloat
    private let note = UIImageView(image: UIImage(systemName: "music.note"))

    init(side: CGFloat, radius: CGFloat) {
        self.side = side
        super.init(frame: .zero)
        contentMode = .scaleAspectFill
        clipsToBounds = true
        backgroundColor = .secondarySystemFill
        layer.cornerRadius = radius
        layer.cornerCurve = .continuous
        note.tintColor = .tertiaryLabel
        note.contentMode = .scaleAspectFit
        add(note)
        NSLayoutConstraint.activate([
            note.centerXAnchor.constraint(equalTo: centerXAnchor),
            note.centerYAnchor.constraint(equalTo: centerYAnchor),
            note.widthAnchor.constraint(equalTo: widthAnchor, multiplier: 0.36),
            note.heightAnchor.constraint(equalTo: heightAnchor, multiplier: 0.36),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    func show(_ new: String?) {
        guard new != address || image == nil else { return }
        address = new
        task?.cancel()
        guard let new else {
            set(nil)
            return
        }
        if let ready = Pictures.shared.ready(new, side: side) {
            set(ready)
            return
        }
        set(nil)
        task = Task { [weak self, side] in
            let image = await Pictures.shared.load(new, side: side)
            guard let self, !Task.isCancelled, self.address == new, let image else { return }
            UIView.transition(
                with: self, duration: 0.2, options: [.transitionCrossDissolve, .allowUserInteraction]
            ) { self.set(image) }
        }
    }

    private func set(_ new: UIImage?) {
        image = new
        note.isHidden = new != nil
    }
}
