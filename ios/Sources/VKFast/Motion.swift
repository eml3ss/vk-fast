// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// Asks the screen for its full rate while something moves: left alone, the
/// system may give a cover that follows the finger only 60 frames a second.
@MainActor
final class FullRate: NSObject {
    static let shared = FullRate()

    private var link: CADisplayLink?
    private var until: CFTimeInterval = 0

    func hold(for seconds: CFTimeInterval) {
        until = max(until, CACurrentMediaTime() + seconds)
        guard link == nil else { return }
        let new = CADisplayLink(target: self, selector: #selector(beat))
        new.preferredFrameRateRange = .init(minimum: 80, maximum: 120, preferred: 120)
        new.add(to: .main, forMode: .common)
        link = new
    }

    @objc private func beat() {
        guard CACurrentMediaTime() > until else { return }
        link?.invalidate()
        link = nil
    }
}

@MainActor
func buzz(_ style: UIImpactFeedbackGenerator.FeedbackStyle) {
    UIImpactFeedbackGenerator(style: style).impactOccurred()
}

/// Over the cover of the song that plays: a small wave, drawn together into
/// dots while paused. Core Animation moves it, the app sleeps.
final class PlayingVeil: UIView {
    /// Parts of the full height each bar goes through. The ends are the same,
    /// and no two take the same time: the wave never looks repeated.
    private static let waves: [(heights: [CGFloat], seconds: CFTimeInterval)] = [
        ([0.34, 0.78, 0.46, 0.66, 0.3, 0.34], 2.1),
        ([0.72, 0.42, 1, 0.56, 0.86, 0.72], 2.5),
        ([0.5, 0.94, 0.6, 0.82, 0.38, 0.5], 2.3),
        ([0.3, 0.56, 0.36, 0.74, 0.5, 0.3], 1.9),
    ]

    private let tall: CGFloat
    private let wide: CGFloat
    private let bars = waves.map { _ in CALayer() }
    private var moves = false
    private var owner: String?

    /// `tall`: the height of the highest bar.
    init(tall: CGFloat) {
        self.tall = tall
        wide = (tall * 0.16).rounded()
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        backgroundColor = .black.withAlphaComponent(0.5)
        alpha = 0
        for bar in bars {
            bar.backgroundColor = UIColor.white.cgColor
            bar.cornerRadius = wide / 2
            bar.bounds = CGRect(x: 0, y: 0, width: wide, height: wide)
            layer.addSublayer(bar)
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    /// `id` is what the cover belongs to: another one in the same cell comes
    /// without the old one fading out.
    func show(_ current: Bool, of id: String) {
        let same = owner == id && window != nil
        owner = id
        let shown: CGFloat = current ? 1 : 0
        if alpha != shown {
            if same {
                UIView.animate(withDuration: 0.25) { self.alpha = shown }
            } else {
                alpha = shown
            }
        }
        move(current && Store.shared.now.status == .playing)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let step = wide * 1.85
        let first = bounds.midX - step * CGFloat(bars.count - 1) / 2
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for (index, bar) in bars.enumerated() {
            bar.position = CGPoint(x: first + step * CGFloat(index), y: bounds.midY)
        }
        CATransaction.commit()
    }

    private func move(_ on: Bool) {
        guard on != moves else { return }
        moves = on
        let still = UIAccessibility.isReduceMotionEnabled
        for (bar, wave) in zip(bars, Self.waves) {
            let now = bar.presentation()?.bounds.height ?? bar.bounds.height
            let goal = on ? max(wide, tall * wave.heights[0]) : wide
            bar.removeAllAnimations()
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            bar.bounds.size.height = goal
            CATransaction.commit()
            // From where the bar is, never with a jump.
            let lead = CABasicAnimation(keyPath: "bounds.size.height")
            lead.fromValue = now
            lead.toValue = goal
            lead.duration = 0.35
            lead.timingFunction = .init(name: .easeInEaseOut)
            bar.add(lead, forKey: "lead")
            guard on, !still else { continue }
            let run = CAKeyframeAnimation(keyPath: "bounds.size.height")
            run.values = wave.heights.map { max(wide, tall * $0) }
            run.calculationMode = .cubic
            run.duration = wave.seconds
            run.beginTime = bar.convertTime(CACurrentMediaTime(), from: nil) + lead.duration
            run.repeatCount = .infinity
            run.preferredFrameRateRange = .init(minimum: 30, maximum: 120, preferred: 60)
            // Still there when the app or the page comes back.
            run.isRemovedOnCompletion = false
            bar.add(run, forKey: "wave")
        }
    }
}
