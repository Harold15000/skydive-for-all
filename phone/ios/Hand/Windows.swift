import UIKit

/// Where on the screen the windows are that other processes draw in an app, such as the sheet to share. What is in one says where it is in it, and
/// the window can be anywhere. For a single question: they move.
final class Windows {
    private let turn: Turn
    private var places: [UInt32: CGAffineTransform?] = [:]

    init(_ turn: Turn) {
        self.turn = turn
    }

    /// Where something of that window is seen. Null if the phone does not say where the window is. Without a window, it is already of the screen.
    func onScreen(_ frame: CGRect, in window: UInt32?, until limit: Limit) throws -> CGRect? {
        guard let window else { return frame }
        if let known = places[window] { return known.map(frame.applying) }
        let place = try Windows.place(of: window, turned: turn, until: limit)
        places[window] = .some(place)
        return place.map(frame.applying)
    }

    /// From where three of its points are: it can be moved, turned and made smaller.
    private static func place(of window: UInt32, turned turn: Turn, until limit: Limit) throws -> CGAffineTransform? {
        let far = 100.0
        let asked = [CGPoint.zero, CGPoint(x: far, y: 0), CGPoint(x: 0, y: far)].map { point in
            Reply({ HandPlace(point, window, $0) }, read: { ($0 as? NSValue)?.cgPointValue })
        }
        do {
            let points = try asked.map { turn.seen(try $0.take(until: limit)) }
            let (corner, right, down) = (points[0], points[1], points[2])
            return CGAffineTransform(a: (right.x - corner.x) / far, b: (right.y - corner.y) / far, c: (down.x - corner.x) / far,
                                     d: (down.y - corner.y) / far, tx: corner.x, ty: corner.y)
        } catch let refusal as Refusal where refusal.status == 500 {
            return nil
        }
    }
}
