import AppKit
import SwiftUI

/// Neutral dark studio palette, typography, and 4pt spacing grid matching
/// `src/app/ui/design.rs`. Forced `.darkAqua` preserves neutral photographic
/// perception regardless of system appearance or accent color.
@MainActor
public enum DesignTokens {
    @MainActor
    public enum Tone {
        public static let deep = srgb(15)
        public static let well = srgb(20)
        public static let window = srgb(22)
        public static let bar = srgb(26)
        public static let card = srgb(32)
        public static let panel = srgb(35)
        public static let field = srgb(38)
        public static let raised = srgb(43)
        public static let outline = srgb(52)
        public static let hover = srgb(59)
        public static let pressed = srgb(67)
        public static let outlineStrong = srgb(82)
        public static let disabled = srgb(110)
        public static let faint = srgb(125)
        public static let muted = srgb(140)
        public static let secondary = srgb(150)
        public static let label = srgb(170)
        public static let soft = srgb(200)
        public static let text = srgb(225)
        public static let strong = srgb(236)
        public static let bright = srgb(250)

        private static func srgb(_ v: CGFloat) -> NSColor {
            NSColor(srgbRed: v / 255.0, green: v / 255.0, blue: v / 255.0, alpha: 1.0)
        }
    }

    public static let accent = NSColor(srgbRed: 62.0 / 255.0, green: 88.0 / 255.0, blue: 115.0 / 255.0, alpha: 1.0)
    public static let accentHover = NSColor(srgbRed: 74.0 / 255.0, green: 104.0 / 255.0, blue: 136.0 / 255.0, alpha: 1.0)
    public static let danger = NSColor(srgbRed: 214.0 / 255.0, green: 120.0 / 255.0, blue: 110.0 / 255.0, alpha: 1.0)
    public static let warning = NSColor(srgbRed: 222.0 / 255.0, green: 184.0 / 255.0, blue: 92.0 / 255.0, alpha: 1.0)

    /// Standard Lightroom-compatible color label sRGB swatches.
    @MainActor
    public enum ColorLabel {
        public static let red = NSColor(srgbRed: 214.0 / 255.0, green: 78.0 / 255.0, blue: 72.0 / 255.0, alpha: 1.0)
        public static let yellow = NSColor(srgbRed: 224.0 / 255.0, green: 192.0 / 255.0, blue: 68.0 / 255.0, alpha: 1.0)
        public static let green = NSColor(srgbRed: 92.0 / 255.0, green: 178.0 / 255.0, blue: 106.0 / 255.0, alpha: 1.0)
        public static let blue = NSColor(srgbRed: 78.0 / 255.0, green: 138.0 / 255.0, blue: 218.0 / 255.0, alpha: 1.0)
        public static let purple = NSColor(srgbRed: 158.0 / 255.0, green: 104.0 / 255.0, blue: 204.0 / 255.0, alpha: 1.0)

        public static func nsColor(for name: String) -> NSColor? {
            switch name.lowercased() {
            case "red": return red
            case "yellow": return yellow
            case "green": return green
            case "blue": return blue
            case "purple": return purple
            default: return nil
            }
        }

        public static func swiftUIColor(for name: String) -> Color? {
            nsColor(for: name).map(Color.init(nsColor:))
        }
    }

    public static func color(_ nsColor: NSColor) -> Color {
        Color(nsColor: nsColor)
    }

    public enum Space {
        public static let xs: CGFloat = 4
        public static let s: CGFloat = 6
        public static let m: CGFloat = 8
        public static let l: CGFloat = 12
        public static let xl: CGFloat = 16
        public static let xxl: CGFloat = 24
    }

    public enum Radius {
        public static let control: CGFloat = 6
        public static let card: CGFloat = 8
        public static let sheet: CGFloat = 10
    }

    @MainActor
    public enum Font {
        public static let micro = NSFont.systemFont(ofSize: 10, weight: .regular)
        public static let caption = NSFont.systemFont(ofSize: 11, weight: .regular)
        public static let label = NSFont.systemFont(ofSize: 12, weight: .regular)
        public static let labelMedium = NSFont.systemFont(ofSize: 12, weight: .medium)
        public static let body = NSFont.systemFont(ofSize: 13, weight: .regular)
        public static let section = NSFont.systemFont(ofSize: 13, weight: .semibold)
        public static let title = NSFont.systemFont(ofSize: 18, weight: .semibold)
        public static let hero = NSFont.systemFont(ofSize: 26, weight: .semibold)
        public static let readout = NSFont.monospacedDigitSystemFont(ofSize: 12, weight: .medium)
        public static let smallReadout = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .regular)
    }

    @MainActor
    public static func darkAppearance() -> NSAppearance? {
        NSAppearance(named: .darkAqua)
    }
}
