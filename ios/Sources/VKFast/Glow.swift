// SPDX-License-Identifier: GPL-3.0-only
import UIKit

/// Soft patches of colour for the glass to bend. They drift by Core
/// Animation alone: the application itself does nothing meanwhile.
final class GlowView: UIView {
    private let patches: [CAGradientLayer]
    private let places: [(CGPoint, CGFloat)]

    /// `places`: the middle of each patch and its size, in parts of the view.
    init(
        colors: [UIColor] = [
            Look.accent, UIColor(red: 0.55, green: 0.36, blue: 0.95, alpha: 1),
            UIColor(red: 0.16, green: 0.72, blue: 0.86, alpha: 1),
        ],
        places: [(CGPoint, CGFloat)] = [
            (CGPoint(x: 0.1, y: 0.05), 1.3), (CGPoint(x: 0.95, y: 0.2), 1.1),
            (CGPoint(x: 0.35, y: 0.95), 1.2),
        ],
        strength: CGFloat = 0.45
    ) {
        self.places = places
        patches = colors.map { color in
            let patch = CAGradientLayer()
            patch.type = .radial
            patch.startPoint = CGPoint(x: 0.5, y: 0.5)
            patch.endPoint = CGPoint(x: 1, y: 1)
            patch.colors = [1, 0.55, 0.16, 0].map {
                color.withAlphaComponent(strength * $0).cgColor
            }
            patch.locations = [0, 0.35, 0.7, 1]
            return patch
        }
        super.init(frame: .zero)
        clipsToBounds = true
        isUserInteractionEnabled = false
        patches.forEach(layer.addSublayer)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        let side = max(bounds.width, bounds.height)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for (patch, (middle, part)) in zip(patches, places) {
            patch.bounds.size = CGSize(width: side * part, height: side * part)
            patch.position = CGPoint(x: bounds.width * middle.x, y: bounds.height * middle.y)
        }
        CATransaction.commit()
    }

    /// Whether the patches drift.
    var moves = false {
        didSet {
            guard moves != oldValue else { return }
            moves ? start() : patches.forEach { $0.removeAnimation(forKey: "drift") }
        }
    }

    /// The system drops the animations of a view that leaves the window.
    override func didMoveToWindow() {
        super.didMoveToWindow()
        if moves, window != nil { start() }
    }

    private func start() {
        guard !UIAccessibility.isReduceMotionEnabled else { return }
        for (index, patch) in patches.enumerated() {
            let drift = CAKeyframeAnimation(keyPath: "transform.translation")
            let reach = CGFloat(34 + index * 12)
            let turn = CGFloat(index) * 2.1
            drift.values = (0...4).map { step in
                let angle = turn + CGFloat(step) * .pi / 2
                return NSValue(
                    cgSize: CGSize(width: cos(angle) * reach, height: sin(angle) * reach * 0.7))
            }
            drift.calculationMode = .cubic
            drift.duration = 9 + Double(index) * 3
            drift.repeatCount = .infinity
            drift.isAdditive = true
            patch.add(drift, forKey: "drift")
        }
    }
}
