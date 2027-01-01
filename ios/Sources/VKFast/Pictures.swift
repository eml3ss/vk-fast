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

extension UIImage {
    /// The colour a cover is remembered by, as the desktop picks it: hues next
    /// to one another count together, and grey art stays grey.
    var mainColor: UIColor? {
        guard let cgImage else { return nil }
        let side = 32
        var points = [UInt8](repeating: 0, count: side * side * 4)
        let drawn = points.withUnsafeMutableBytes { bytes -> Bool in
            guard
                let context = CGContext(
                    data: bytes.baseAddress, width: side, height: side, bitsPerComponent: 8,
                    bytesPerRow: side * 4, space: CGColorSpaceCreateDeviceRGB(),
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            context.interpolationQuality = .medium
            context.draw(cgImage, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }
        guard drawn else { return nil }
        var bins = [SIMD4<Float>](repeating: .zero, count: 12)
        var (light, colored): (Float, Int) = (0, 0)
        for start in stride(from: 0, to: points.count, by: 4) {
            let (red, green, blue) = (
                Float(points[start]), Float(points[start + 1]), Float(points[start + 2])
            )
            let bright = red * 0.21 + green * 0.72 + blue * 0.07
            light += bright
            let high = max(red, green, blue)
            let chroma = high - min(red, green, blue)
            guard bright >= 12, high >= 48, chroma >= 24 else { continue }
            colored += 1
            let hue =
                high == red
                ? (green - blue) / chroma
                : high == green ? 2 + (blue - red) / chroma : 4 + (red - green) / chroma
            let weight = chroma + 32
            bins[(Int((hue * 2).rounded(.down)) + 12) % 12] +=
                SIMD4(red, green, blue, 1) * weight
        }
        let count = side * side
        guard colored >= count / 50 else {
            return UIColor(white: CGFloat(light / Float(count) / 255), alpha: 1)
        }
        let groups = bins.indices.map { bins[($0 + 11) % 12] + bins[$0] + bins[($0 + 1) % 12] }
        guard let best = groups.max(by: { $0.w < $1.w }), best.w > 0 else { return nil }
        let part = best / best.w / 255
        return UIColor(
            red: CGFloat(part.x), green: CGFloat(part.y), blue: CGFloat(part.z), alpha: 1)
    }
}

/// Dark at the foot of a cover, for the glass play button to show on any.
final class FootShade: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    /// Enough steps for an even S-curve.
    private static let steps = (0...10).map { CGFloat($0) / 10 }

    /// Over the picture, and cut to its shape by it.
    init(on picture: Picture) {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        picture.add(self)
        fill(picture)
        guard let layer = layer as? CAGradientLayer else { return }
        layer.locations = Self.steps.map { NSNumber(value: 0.45 + 0.55 * $0) }
        layer.colors = Self.steps.map { step in
            UIColor.black.withAlphaComponent(0.6 * step * step * (3 - 2 * step)).cgColor
        }
    }

    required init?(coder: NSCoder) { fatalError() }
}

/// The cover's colour behind the top of its page, gone where the songs begin.
final class CoverGlow: UIView {
    override class var layerClass: AnyClass { CAGradientLayer.self }

    /// Enough steps for an even S-curve.
    private static let steps = (0...14).map { CGFloat($0) / 14 }
    private var color: UIColor?

    init() {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        layer.zPosition = -1
        (layer as? CAGradientLayer)?.locations = Self.steps.map { NSNumber(value: $0) }
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (glow: Self, _) in
            glow.draw(animated: false)
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    /// A cover on its way changes nothing yet.
    func show(_ new: UIColor?) {
        guard let new, new != color else { return }
        color = new
        draw(animated: window != nil)
    }

    private func draw(animated: Bool) {
        guard let color, let layer = layer as? CAGradientLayer else { return }
        var (hue, full, bright): (CGFloat, CGFloat, CGFloat) = (0, 0, 0)
        color.getHue(&hue, saturation: &full, brightness: &bright, alpha: nil)
        // The names stand on it: never as bright, or as dark, as they are.
        let dark = traitCollection.userInterfaceStyle == .dark
        let shown =
            dark
            ? UIColor(
                hue: hue, saturation: full, brightness: bright.clamped(0.24...0.62), alpha: 1)
            : UIColor(hue: hue, saturation: full * 0.55, brightness: max(bright, 0.88), alpha: 1)
        let colors = Self.steps.map { place in
            let left = 1 - place
            return shown.withAlphaComponent(0.85 * left * left * (3 - 2 * left)).cgColor
        }
        if animated {
            let change = CABasicAnimation(keyPath: "colors")
            change.fromValue =
                layer.presentation()?.colors ?? layer.colors
                ?? colors.map { $0.copy(alpha: 0) ?? $0 }
            change.duration = 0.35
            layer.add(change, forKey: "colors")
        }
        layer.colors = colors
    }

    /// From over the edge of the screen down to `height` of the page, longer
    /// as the page is pulled down.
    func lay(in scroll: UIScrollView, height: CGFloat) {
        let inset = scroll.adjustedContentInset.top
        let pulled = max(0, -(scroll.contentOffset.y + inset))
        let place = CGRect(
            x: 0, y: -inset - pulled, width: scroll.bounds.width,
            height: inset + height + pulled)
        if frame != place { frame = place }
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
