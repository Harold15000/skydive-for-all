import CryptoKit
import ImageIO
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
        /// How the screen is, and since when it is so. Only looked at while a password may not be where iOS says.
        var last: (glimpse: Glimpse, since: DispatchTime)?
        while true {
            guard !before.isLocked else { throw Refusal.locked }
            let jpeg = try Reply({ HandPicture(quality, $0) }, read: { $0 as? Data }).take(until: limit)
            let after = try state(until: limit)
            guard !after.isLocked else { throw Refusal.locked }
            if after.front.process == before.front.process, after.under == before.under, after.turn == before.turn {
                if !passwordIsThere(still: 0), let now = Glimpse(jpeg), last?.glimpse.isAlmost(now) != true { last = (now, .now()) }
                // One in which it is not known where a password is does not go out.
                if passwordIsThere(still: last?.since.passed ?? 0) {
                    let hash = SHA256.hash(data: jpeg).prefix(16).map { String(format: "%02x", $0) }.joined()
                    let covers = Phone.cover(before)
                    return Picture(jpeg: jpeg, hash: hash, state: after, cover: covers + Phone.cover(after).filter { !covers.contains($0) })
                }
                usleep(20_000)
            }
            // It is not known if it is a picture of one or of the other: another one is taken.
            before = after
        }
    }

    /// A picture in small and in grey, to see whether the screen moves.
    private struct Glimpse {
        private static let (width, height) = (100, 200)
        private var dots = [UInt8](repeating: 0, count: width * height)

        init?(_ jpeg: Data) {
            let small = [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceThumbnailMaxPixelSize: 300] as CFDictionary
            guard let source = CGImageSourceCreateWithData(jpeg as CFData, nil), let image = CGImageSourceCreateThumbnailAtIndex(source, 0, small) else { return nil }
            let (width, height) = (Glimpse.width, Glimpse.height)
            let isDrawn = dots.withUnsafeMutableBytes { dots in
                let context = CGContext(data: dots.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                                        space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)
                context?.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
                return context != nil
            }
            if !isDrawn { return nil }
        }

        /// The cursor comes and goes, and that is not to move.
        func isAlmost(_ other: Glimpse) -> Bool {
            zip(dots, other.dots).reduce(0) { $0 + (abs(Int($1.0) - Int($1.1)) > 20 ? 1 : 0) } < 30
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
