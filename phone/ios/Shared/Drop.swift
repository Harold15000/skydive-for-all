import SwiftUI

extension Color {
    init(hex: UInt32) {
        self.init(red: Double(hex >> 16 & 0xFF) / 255, green: Double(hex >> 8 & 0xFF) / 255, blue: Double(hex & 0xFF) / 255)
    }

    /// In the dark, one is the other.
    static let paper = Color(.paper)
    static let ink = Color(.ink)
    /// What is on the paper.
    static let card = Color(.card)
    /// The only one there is besides them: what is on, what goes forward and what is pointed at. It is the one of the drop.
    static let sky = Color(hex: 0x1F7DFF)
}

/// The sign of the project: a drop whose corner points up and to the left. It is the hull of two circles, so it is a formula and not a drawing. Its
/// measures are hundredths of the side of its box.
struct Drop: Shape {
    var across = 74.0
    /// Its outline, this much further out.
    var grow = 0.0

    func path(in box: CGRect) -> Path {
        let unit = box.width / 100
        let part = across / 65
        let (large, small, reach) = (30.5 * part + grow, 8.4 * part + grow, 36.6 * part)
        let turn = Angle(radians: acos((large - small) / reach))
        let corner = Angle(degrees: 225)
        func point(_ far: Double) -> CGPoint { CGPoint(x: box.midX + far * unit, y: box.midY + far * unit) }
        // From side to side it is centred, so the large circle is a little lower than the middle.
        let low = 2.5 * part
        var path = Path()
        path.addArc(center: point(low), radius: large * unit, startAngle: corner + turn, endAngle: corner - turn + .degrees(360), clockwise: false)
        path.addArc(center: point(low - reach * 0.5.squareRoot()), radius: small * unit, startAngle: corner - turn, endAngle: corner + turn, clockwise: false)
        path.closeSubpath()
        return path
    }
}

/// How the drop is at a moment. These few numbers are all that it says of the engine.
struct Pose: Equatable {
    /// How much light it has in it, and how much of it gets to the other side.
    var light = 0.72
    var even = 0.12
    /// Where it comes from, in degrees: from below, on the right.
    var from = 45.0
    /// How full of it the drop is.
    var fill = 0.0
    var scale = 1.0
    /// 0 is gray.
    var color = 1.0
    /// How loud is what goes out of it.
    var echo = 0.0

    static let rest = Pose(.idle)

    /// So many seconds after it began, with somebody talking this loud, from 0 to 1.
    init(_ face: Face, at time: Double = 0, level: Double = 0.75) {
        switch face {
        case .idle: light += 0.07 * sin(time / 5 * 2 * .pi)
        case .listening: (light, even, scale, echo) = (0.75 + 0.75 * level, 0.35 + 0.65 * level, 1 + 0.025 * level, level)
        case .thinking, .working: (light, even, from) = (1.05, 0, 45 + time / 2.2 * 360)
        case .happy: (light, even, fill) = (1.3, 0.95, 0.2)
        case .worried, .resting: (light, even, color) = (0.35, 0.2, 0)
        }
    }

    /// On its way to another one, from 0 to 1.
    func towards(_ other: Pose, _ part: Double) -> Pose {
        let part = part < 0.5 ? 4 * pow(part, 3) : 1 - pow(2 - 2 * part, 3) / 2
        func between(_ one: Double, _ other: Double) -> Double { one + (other - one) * part }
        var pose = self
        pose.light = between(light, other.light)
        pose.even = between(even, other.even)
        // Round the short way.
        pose.from = between(from, from + remainder(other.from - from, 360))
        pose.fill = between(fill, other.fill)
        pose.scale = between(scale, other.scale)
        pose.color = between(color, other.color)
        pose.echo = between(echo, other.echo)
        return pose
    }
}

/// The drop, with its light.
struct Sign: View {
    let pose: Pose
    /// The side of its box, in points. Its light and what goes out of it take more, over what is around.
    let size: Double
    /// In seconds, for what goes out of it.
    var time = 0.0

    /// A pale edge would eat the shape.
    private var isSmall: Bool { size <= 32 }
    private static let room = 0.25

    var body: some View {
        Canvas { context, whole in
            let side = whole.width / (1 + 2 * Sign.room)
            draw(in: context, CGRect(x: side * Sign.room, y: side * Sign.room, width: side, height: side))
        }
        .frame(width: size * (1 + 2 * Sign.room), height: size * (1 + 2 * Sign.room))
        .padding(-size * Sign.room)
        .accessibilityHidden(true)
    }

    private func draw(in context: GraphicsContext, _ box: CGRect) {
        let unit = box.width / 100
        let across = 74 * pose.scale
        let drop = Drop(across: across).path(in: box)
        func color(_ full: UInt32, _ gray: UInt32) -> Color { Color(hex: gray).mix(with: Color(hex: full), by: pose.color, in: .device) }
        func point(_ x: Double, _ y: Double) -> CGPoint { CGPoint(x: box.midX + x * unit, y: box.midY + y * unit) }

        // The voice goes out of it with its own shape, and gets thinner on its way.
        if pose.echo > 0.01 {
            for number in 0..<3 {
                let part = (Double(number) + (time * 0.9).truncatingRemainder(dividingBy: 1)) / 3
                let ring = Drop(across: across, grow: 3 + 23 * part * (0.55 + 0.45 * pose.echo)).path(in: box)
                let strength = 0.5 * pose.echo * (1 - part) * min(1, part * 6)
                context.stroke(ring, with: .color(Color(hex: 0x2C8AFF).opacity(strength)), lineWidth: (1.5 - part) * unit)
            }
        }
        context.drawLayer { under in
            under.addFilter(.blur(radius: 4.6 * unit))
            let shade = color(0x0B46C8, 0x5B6472).opacity(0.24 + 0.06 * pose.light)
            under.fill(drop.offsetBy(dx: 0, dy: 5.5 * unit), with: .color(shade))
        }
        let colors = Gradient(stops: [
            .init(color: color(isSmall ? 0x0A4BE0 : 0x0B52EA, 0x8A93A1), location: 0),
            .init(color: color(0x2C8AFF, 0xAEB6C1), location: 0.46),
            .init(color: color(isSmall ? 0x6FBCFF : 0x9BD6FF, 0xD5DAE1), location: 1),
        ])
        context.fill(drop, with: .linearGradient(colors, startPoint: point(-33, -33), endPoint: point(34, 34)))
        if pose.fill > 0 { context.fill(drop, with: .color(Color(hex: 0xBFE6FF).opacity(pose.fill))) }
        context.drawLayer { inside in
            inside.opacity = isSmall ? 0.8 : 1
            inside.clip(to: drop)
            let angle = Angle(degrees: pose.from).radians
            let (x, y) = (cos(angle) * 34, sin(angle) * 34)
            let fades = Gradient(stops: [
                .init(color: .white.opacity(pose.even), location: 0),
                .init(color: .white.opacity(0.55 + 0.45 * pose.even), location: 0.48),
                .init(color: .white, location: 1),
            ])
            inside.clipToLayer { mask in
                mask.fill(Path(box), with: .linearGradient(fades, startPoint: point(-x * 0.85, -y * 0.85), endPoint: point(x * 0.8, y * 0.8)))
            }
            inside.drawLayer { glow in
                glow.addFilter(.blur(radius: ((isSmall ? 2.6 : 3) + 1.9 * pose.light) * unit))
                glow.stroke(drop, with: .color(.white), lineWidth: ((isSmall ? 7 : 11) + 11 * pose.light) * unit)
            }
            guard !isSmall else { return }
            inside.drawLayer { edge in
                edge.addFilter(.blur(radius: 1.3 * unit))
                edge.stroke(drop, with: .color(.white), lineWidth: 2.6 * unit)
            }
        }
        context.stroke(drop, with: .color(color(0x3F8DFA, 0x9AA3B0).opacity(isSmall ? 0.55 : 0.38)), lineWidth: (isSmall ? 1.6 : 0.6) * unit)
    }
}
