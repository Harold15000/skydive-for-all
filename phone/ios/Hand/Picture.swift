import CryptoKit
import UIKit

/// A picture of the screen, with what was there while it was taken.
struct Picture {
    let jpeg: Data
    /// The same screen gives the same bytes, so this tells whether something has changed.
    let hash: String
    let state: Phone.State
    /// What must not be seen in it.
    let cover: [CGRect]

    var headers: [(name: String, value: String)] {
        let size = state.turn.size
        var headers = [("X-Hash", hash), ("X-Turn", "\(state.turn.number)"), ("X-Size", "\(Int(size.width))x\(Int(size.height))"), ("X-App", state.front.id)]
        if let under = state.under { headers.append(("X-Under", under.id)) }
        if !cover.isEmpty { headers.append(("X-Cover", cover.map(Picture.sides).joined(separator: ";"))) }
        return headers
    }

    /// `x,y,w,h`, in whole points that hold all of it.
    static func sides(of frame: CGRect) -> String {
        let whole = frame.integral
        return "\(Int(whole.minX)),\(Int(whole.minY)),\(Int(whole.width)),\(Int(whole.height))"
    }
}

extension Phone {
    /// `quality`: from 0 to 1.
    func picture(quality: Double, until limit: Limit) throws -> Picture {
        var before = try state(until: limit)
        while true {
            guard !before.isLocked else { throw Refusal.locked }
            let jpeg = try Reply({ HandPicture(quality, $0) }, read: { $0 as? Data }).take(until: limit)
            let after = try state(until: limit)
            guard !after.isLocked else { throw Refusal.locked }
            if after.front.process == before.front.process, after.under == before.under, after.turn == before.turn {
                let hash = SHA256.hash(data: jpeg).prefix(16).map { String(format: "%02x", $0) }.joined()
                let covers = Phone.cover(before)
                return Picture(jpeg: jpeg, hash: hash, state: after, cover: covers + Phone.cover(after).filter { !covers.contains($0) })
            }
            // It is not known if it is a picture of one or of the other: another one is taken.
            before = after
        }
    }

    /// With the keyboard in a password, the phone shows the last letter for a moment: in the field, and over the key that was pressed.
    private static func cover(_ state: State) -> [CGRect] {
        guard let focus = state.focus, focus.element.isSecure else { return [] }
        let screen = state.turn.screen
        // There is one and it is not known where.
        if focus.keyboard?.isNull == true { return [screen] }
        var cover = [focus.element.frame.insetBy(dx: -4, dy: -4)]
        if let keyboard = focus.keyboard, keyboard.isSound {
            // The big letter of a key of the first row comes some 60 points out of the keyboard.
            let top = keyboard.minY - 80
            cover.append(CGRect(x: 0, y: top, width: screen.width, height: screen.maxY - top))
        }
        return cover.filter(\.isSound).map { $0.integral.intersection(screen) }.filter { !$0.isEmpty }
    }
}
