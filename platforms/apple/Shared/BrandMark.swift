import SwiftUI

/// Two devices touching, from assets/brand/nearlane-symbol-black.svg.
struct BrandMark: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        // Each corner is where the edges would meet, with its radius.
        let corners: [(x: CGFloat, y: CGFloat, radius: CGFloat)] = [
            (124, 124, 26), (124, 26, 20), (230, 26, 20), (230, 132, 20), (132, 132, 26), (132, 230, 20), (26, 230, 20), (26, 124, 20),
        ]
        path.move(to: CGPoint(x: 72, y: 124))
        for (index, corner) in corners.enumerated() {
            let next = corners[(index + 1) % corners.count]
            path.addArc(tangent1End: CGPoint(x: corner.x, y: corner.y), tangent2End: CGPoint(x: next.x, y: next.y), radius: corner.radius)
        }
        path.closeSubpath()
        let side = min(rect.width, rect.height)
        return path.applying(
            CGAffineTransform(translationX: rect.midX - side / 2, y: rect.midY - side / 2).scaledBy(x: side / 256, y: side / 256))
    }
}
