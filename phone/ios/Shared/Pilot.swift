import SwiftUI

extension Color {
    init(hex: UInt32) {
        self.init(red: Double(hex >> 16 & 0xFF) / 255, green: Double(hex >> 8 & 0xFF) / 255, blue: Double(hex & 0xFF) / 255)
    }

    static let ink = Color(hex: 0x07193D)
    static let teal = Color(hex: 0x13D5B5)
}

extension Tone {
    /// The light of the eyes. They are always on the visor, which is dark.
    var light: Color {
        switch self {
        case .neutral: Color(hex: 0x58FFC9)
        case .accent: Color(hex: 0xEBF8FF)
        case .warning: Color(hex: 0xFFAD4F)
        case .success: Color(hex: 0xA1FF89)
        case .danger: Color(hex: 0xFF726A)
        }
    }
}

/// The eyes of the pilot, as `src/companion.rs` draws them: in a square of 96 by 96, with the middle of the visor in its centre.
struct Eyes: Shape {
    let face: Face
    /// To the right, down, and half of how tall they are.
    var glance = 0.0
    var rise = 0.0
    var height = 8.0

    /// Still, with this face.
    init(_ face: Face) {
        self.init(face, at: 0, level: 0.75)
    }

    /// So many milliseconds after it began, with somebody talking this loud, from 0 to 1.
    init(_ face: Face, at ms: Double, level: Double) {
        self.face = face
        switch face {
        case .idle, .happy, .worried: break
        case .listening: (height, rise) = (4 + 7 * level, -1)
        case .thinking: (glance, rise, height) = (1.6 + 2.6 * cos(2 * .pi * ms / 1720), -4, 6.2)
        case .working: (glance, rise) = (4.2 * sin(2 * .pi * ms / 980), 1)
        case .resting: rise = 2
        }
    }

    func path(in box: CGRect) -> Path {
        let unit = box.width / 96
        var both = Path()
        for side in [-1.0, 1.0] {
            // Outwards on both sides, and down.
            func point(_ x: Double, _ y: Double) -> CGPoint {
                CGPoint(x: box.midX + (glance + side * (10.3 + x)) * unit, y: box.midY + (rise + y) * unit)
            }
            func line(from start: CGPoint, to end: CGPoint, thick: Double) {
                var line = Path()
                line.move(to: start)
                line.addLine(to: end)
                both.addPath(line.strokedPath(StrokeStyle(lineWidth: thick * unit, lineCap: .round)))
            }
            switch face {
            case .idle, .listening, .thinking: line(from: point(0, 3.95 - height), to: point(0, height - 3.95), thick: 7.9)
            case .working: both.addEllipse(in: CGRect(origin: point(0, 0), size: .zero).insetBy(dx: -4.9 * unit, dy: -4.9 * unit))
            case .worried: line(from: point(-4.8, -2.7), to: point(4.8, 2.7), thick: 5.4)
            case .resting: line(from: point(-5.2, 0), to: point(5.2, 0), thick: 5.2)
            case .happy:
                var arch = Path()
                arch.addArc(center: point(0, 3.4), radius: 6.1 * unit, startAngle: .degrees(180), endAngle: .zero, clockwise: false)
                both.addPath(arch.strokedPath(StrokeStyle(lineWidth: 4.7 * unit, lineCap: .round)))
            }
        }
        return both
    }
}
