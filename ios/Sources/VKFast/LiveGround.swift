// SPDX-License-Identifier: GPL-3.0-only
import AVFAudio
import UIKit

/// The ground of the player: the colours of the cover as large soft spots that
/// turn round slowly, faster where the music is loud, and swell with its bass.
/// They move only while it plays and is seen.
final class LiveGround: UIView {
    /// How dark it is for the words over it.
    static let shade: CGFloat = 0.6

    var plays = false { didSet { if plays != oldValue { follow() } } }
    var seen = false { didSet { if seen != oldValue { follow() } } }

    /// Places and sizes in parts of the view, the size in those of its height.
    private struct Spot {
        let layer = CALayer()
        var size: CGFloat
        var at: CGPoint
        /// Radians in a second, and where it begins.
        var turn: CGFloat
        var phase: CGFloat
        /// How much larger the bass makes it.
        var swell: CGFloat
    }

    private let base = Picture(softly: 60)
    private let dark = CALayer()
    private let spots = [
        Spot(size: 0.95, at: CGPoint(x: 0.1, y: 0.2), turn: 0.15, phase: 0.6, swell: 0.16),
        Spot(size: 0.85, at: CGPoint(x: 1, y: 0.5), turn: -0.11, phase: 2.4, swell: 0.24),
        Spot(size: 0.9, at: CGPoint(x: 0.2, y: 0.88), turn: 0.09, phase: 4.2, swell: 0.18),
    ]
    private var address: String?
    private var task: Task<Void, Never>?
    private var link: CADisplayLink?
    private var last: CFTimeInterval = 0
    /// The time of the spots, which goes with the music.
    private var time: CGFloat = 0
    /// From 0 at rest to 1: they start and stop gently.
    private var pace: CGFloat = 0
    private var beat = Beat(bass: 0, loud: 0)
    /// How long the sound is on its way to the ear: to wireless headphones
    /// long enough to be seen.
    private var late: TimeInterval = 0
    private var lateAsked: CFTimeInterval = 0

    init() {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        clipsToBounds = true
        backgroundColor = .black
        add(base)
        base.fill(self)
        for spot in spots { layer.addSublayer(spot.layer) }
        dark.backgroundColor = UIColor.black.cgColor
        dark.opacity = Float(Self.shade)
        layer.addSublayer(dark)
    }

    required init?(coder: NSCoder) { fatalError() }

    // MARK: Colours

    func show(_ new: String?) {
        guard new != address else { return }
        address = new
        base.show(new)
        task?.cancel()
        guard let new else { return put(nil) }
        task = Task { [weak self] in
            let image = await Pictures.shared.load(new, side: 60, soft: true)
            guard !Task.isCancelled else { return }
            guard let image else {
                // Asked for again with the next change.
                if self?.address == new { self?.address = nil }
                return
            }
            let spot = await Task.detached(priority: .userInitiated) { Self.spot(of: image) }.value
            guard let self, !Task.isCancelled, self.address == new else { return }
            self.put(spot?.cgImage)
        }
    }

    /// One melts into the other.
    private func put(_ image: CGImage?) {
        for spot in spots {
            if window != nil, let image, spot.layer.contents != nil {
                let change = CABasicAnimation(keyPath: "contents")
                change.fromValue = spot.layer.presentation()?.contents ?? spot.layer.contents
                change.toValue = image
                change.duration = 0.8
                spot.layer.add(change, forKey: "contents")
            }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            spot.layer.contents = image
            CATransaction.commit()
        }
    }

    /// The blurred cover as a round spot, gone towards its edge.
    nonisolated private static func spot(of image: UIImage) -> UIImage? {
        let side = 160
        let space = CGColorSpaceCreateDeviceRGB()
        guard let picture = image.cgImage,
            let context = CGContext(
                data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
                space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        let steps = (0...12).map { CGFloat($0) / 12 }
        let colors = steps.map { step in
            let left = 1 - step
            return UIColor(white: 0, alpha: left * left * (3 - 2 * left)).cgColor
        }
        guard
            let fade = CGGradient(
                colorsSpace: space, colors: colors as CFArray, locations: steps)
        else { return nil }
        context.interpolationQuality = .medium
        context.draw(picture, in: CGRect(x: 0, y: 0, width: side, height: side))
        context.setBlendMode(.destinationIn)
        let middle = CGPoint(x: side / 2, y: side / 2)
        context.drawRadialGradient(
            fade, startCenter: middle, startRadius: 0, endCenter: middle,
            endRadius: CGFloat(side) / 2, options: .drawsAfterEndLocation)
        return context.makeImage().map(UIImage.init(cgImage:))
    }

    // MARK: Movement

    private func follow() {
        if seen, plays, link == nil, !UIAccessibility.isReduceMotionEnabled {
            let new = CADisplayLink(target: Ticker(self), selector: #selector(Ticker.tick))
            new.preferredFrameRateRange = .init(minimum: 30, maximum: 60, preferred: 60)
            new.add(to: .main, forMode: .common)
            last = CACurrentMediaTime()
            link = new
        } else if !seen {
            rest()
        }
    }

    private func rest() {
        link?.invalidate()
        link = nil
        pace = 0
    }

    /// A display link holds its target: this one lets the view go.
    private final class Ticker: NSObject {
        weak var ground: LiveGround?
        init(_ ground: LiveGround) { self.ground = ground }
        @MainActor @objc func tick() { ground?.step() }
    }

    private func step() {
        let now = CACurrentMediaTime()
        let passed = (now - last).clamped(0...0.1)
        last = now
        if now - lateAsked > 2 {
            lateAsked = now
            let session = AVAudioSession.sharedInstance()
            late = session.outputLatency + session.ioBufferDuration
        }
        beat = Store.shared.core.beat(passed: passed, late: late)
        pace += ((plays ? 1 : 0) - pace) * (1 - exp(-passed / 0.45))
        // Paused, they come to rest before the frames stop.
        if !plays, pace < 0.01, beat.bass < 0.01, beat.loud < 0.02 { return rest() }
        let speed = 0.7 + 0.9 * CGFloat(beat.loud) + 1.8 * CGFloat(beat.bass)
        time += passed * pace * speed
        lay()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        dark.frame = bounds
        for spot in spots {
            let side = bounds.height * spot.size
            spot.layer.bounds = CGRect(x: 0, y: 0, width: side, height: side)
        }
        CATransaction.commit()
        lay()
    }

    private func lay() {
        let bass = CGFloat(beat.bass)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for spot in spots {
            let way = time * 0.23 + spot.phase
            spot.layer.position = CGPoint(
                x: bounds.width * (spot.at.x + 0.16 * sin(way)),
                y: bounds.height * (spot.at.y + 0.07 * cos(way * 0.8)))
            // Out of round, the turning spot flows rather than wheels.
            let large = 1 + spot.swell * bass
            let flat = 1 + 0.14 * sin(way * 1.3)
            spot.layer.transform = CATransform3DRotate(
                CATransform3DMakeScale(large * flat, large / flat, 1),
                spot.phase + time * spot.turn, 0, 0, 1)
        }
        dark.opacity = Float(Self.shade - 0.1 * bass)
        CATransaction.commit()
    }
}

/// The quality the song sounds in, small between the times.
final class QualityMark: UIView {
    private let name = UILabel()

    init() {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        alpha = 0
        backgroundColor = .white.withAlphaComponent(0.14)
        cornerConfiguration = .capsule()
        name.font = .rounded(10.5, .semibold, style: .caption2)
        name.textColor = .white.withAlphaComponent(0.7)
        add(name)
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 17),
            name.centerYAnchor.constraint(equalTo: centerYAnchor),
            name.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 7),
            name.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -7),
        ])
    }

    required init?(coder: NSCoder) { fatalError() }

    private var shown: String?

    /// Nothing while it is not known.
    func show(_ new: String?, animated: Bool) {
        guard new != shown else { return }
        shown = new
        if let new {
            name.text = new
            accessibilityLabel = say("Качество", "Quality") + ": " + new
        }
        isAccessibilityElement = new != nil
        let change = { self.alpha = new == nil ? 0 : 1 }
        guard animated else { return change() }
        UIView.animate(
            withDuration: 0.25, delay: 0, options: [.allowUserInteraction, .beginFromCurrentState],
            animations: change)
    }
}
