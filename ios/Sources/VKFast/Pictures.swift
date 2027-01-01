// SPDX-License-Identifier: GPL-3.0-only
import CoreImage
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

    func ready(_ address: String, side: CGFloat, soft: Bool = false) -> UIImage? {
        memory.object(forKey: key(address, side, soft) as NSString)
    }

    private func key(_ address: String, _ side: CGFloat, _ soft: Bool) -> String {
        "\(Int(side))\(soft ? "~" : "|")\(address)"
    }

    /// `side`: the longer one it is shown at, in points. `soft`: blurred, for
    /// a ground the screen does not have to blur anew in every frame.
    func load(_ address: String, side: CGFloat, soft: Bool = false) async -> UIImage? {
        if let ready = ready(address, side: side, soft: soft) { return ready }
        let key = key(address, side, soft)
        if let running = loading[key] { return await running.value }
        guard let url = URL(string: address), url.scheme == "https" else { return nil }
        let pixels = side * UITraitCollection.current.displayScale.clamped(2...3)
        let session = session
        let task = Task.detached(priority: .userInitiated) { () -> UIImage? in
            guard let (data, answer) = try? await session.data(from: url),
                (answer as? HTTPURLResponse)?.statusCode == 200
            else { return nil }
            let image = Self.small(data, pixels: pixels)
            return soft ? image.flatMap(Self.blurred) : image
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

    /// The picture's own file.
    func whole(_ address: String) async -> Data? {
        guard let url = URL(string: address), url.scheme == "https",
            let (data, answer) = try? await session.data(from: url),
            (answer as? HTTPURLResponse)?.statusCode == 200
        else { return nil }
        return data
    }

    nonisolated private static let painter = CIContext(options: [.cacheIntermediates: false])

    nonisolated private static func blurred(_ image: UIImage) -> UIImage? {
        guard let plain = image.cgImage else { return nil }
        let whole = CIImage(cgImage: plain)
        let soft = whole.clampedToExtent()
            .applyingGaussianBlur(sigma: whole.extent.width * 0.09)
            .applyingFilter("CIColorControls", parameters: [kCIInputSaturationKey: 1.35])
            .cropped(to: whole.extent)
        return painter.createCGImage(soft, from: whole.extent).map(UIImage.init(cgImage:))
    }

    /// VK's mood icons are Lottie files around one picture, kept in them as
    /// `data:image/png;base64,…`.
    nonisolated private static func picture(inAnimation data: Data) -> Data? {
        guard let file = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let assets = file["assets"] as? [[String: Any]]
        else { return nil }
        let layers = file["layers"] as? [[String: Any]] ?? []
        let shown = layers.first { $0["ty"] as? Int == 2 }?["refId"] as? String
        let pictures = assets.filter {
            ($0["p"] as? String)?.hasPrefix("data:image/") == true
        }
        let picture = pictures.first { $0["id"] as? String == shown } ?? pictures.first
        guard let text = picture?["p"] as? String, let comma = text.firstIndex(of: ",") else {
            return nil
        }
        return Data(
            base64Encoded: String(text[text.index(after: comma)...]),
            options: .ignoreUnknownCharacters)
    }

    nonisolated private static func small(_ data: Data, pixels: CGFloat) -> UIImage? {
        let plain = [kCGImageSourceShouldCache: false] as CFDictionary
        let data = data.first == UInt8(ascii: "{") ? picture(inAnimation: data) ?? data : data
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

extension UIImage {
    /// What is left of it in one point.
    var average: UIColor? {
        guard let cgImage else { return nil }
        var point = [UInt8](repeating: 0, count: 4)
        let drawn = point.withUnsafeMutableBytes { bytes -> Bool in
            guard
                let context = CGContext(
                    data: bytes.baseAddress, width: 1, height: 1, bitsPerComponent: 8,
                    bytesPerRow: 4, space: CGColorSpaceCreateDeviceRGB(),
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            context.interpolationQuality = .medium
            context.draw(cgImage, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            return true
        }
        guard drawn else { return nil }
        let part = point.map { CGFloat($0) / 255 }
        return UIColor(red: part[0], green: part[1], blue: part[2], alpha: 1)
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
    /// Called with each picture as it is shown.
    var changed: ((UIImage?) -> Void)?
    private let side: CGFloat
    private let soft: Bool
    private let note = UIImageView(image: UIImage(systemName: "music.note"))

    /// An icon as it is, with nothing in its place until it comes.
    convenience init(icon side: CGFloat) {
        self.init(side: side, radius: 0)
        contentMode = .scaleAspectFit
        backgroundColor = .clear
        note.alpha = 0
    }

    /// A blurred ground: the old one stays until the new one melts into it.
    convenience init(softly side: CGFloat) {
        self.init(side: side, radius: 0, soft: true)
        backgroundColor = .clear
        note.alpha = 0
    }

    init(side: CGFloat, radius: CGFloat, soft: Bool = false) {
        self.side = side
        self.soft = soft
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
        if let ready = Pictures.shared.ready(new, side: side, soft: soft) {
            soft && window != nil ? melt(into: ready) : set(ready)
            return
        }
        if !soft { set(nil) }
        task = Task { [weak self, side, soft] in
            let image = await Pictures.shared.load(new, side: side, soft: soft)
            guard let self, !Task.isCancelled, self.address == new, let image else { return }
            self.melt(into: image)
        }
    }

    private func melt(into image: UIImage) {
        UIView.transition(
            with: self, duration: soft ? 0.5 : 0.2,
            options: [.transitionCrossDissolve, .allowUserInteraction]
        ) { self.set(image) }
    }

    private func set(_ new: UIImage?) {
        image = new
        changed?(new)
        note.isHidden = new != nil
    }
}
