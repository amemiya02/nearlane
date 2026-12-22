import SwiftUI

/// Distances between things. Everything is a multiple of four.
enum Space {
    /// Within one element, such as an icon and its label.
    static let tight: CGFloat = 4
    /// Between elements that belong together.
    static let near: CGFloat = 8
    /// Inside cards and between rows.
    static let inset: CGFloat = 12
    /// Between groups.
    static let group: CGFloat = 20
}

enum Radius {
    static let badge: CGFloat = 8
    static let card: CGFloat = 12
}

/// Colours by meaning. The accent colour comes from the asset catalogue, light and dark.
extension ShapeStyle where Self == Color {
    /// Behind white text. The accent colour is too light for that in dark mode.
    static var accentFill: Color { Color(red: 217 / 255, green: 59 / 255, blue: 24 / 255) }
    static var success: Color { .green }
    /// Also for text, for which the orange and red of the system are too light on white.
    static var warning: Color { Color(light: .init(red: 0.6, green: 0.34, blue: 0), dark: .orange) }
    static var danger: Color { Color(light: .init(red: 0.78, green: 0.08, blue: 0.12), dark: .init(red: 1, green: 0.42, blue: 0.4)) }
}

extension Color {
    init(light: Color, dark: Color) {
        #if os(macOS)
        self.init(nsColor: NSColor(name: nil) { NSColor($0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light) })
        #else
        self.init(uiColor: UIColor { UIColor($0.userInterfaceStyle == .dark ? dark : light) })
        #endif
    }
}

extension [String] {
    /// Facts in one line, like “Sent · 12 MB”. If there is no space, no line begins with a dot.
    var asFacts: String { filter { !$0.isEmpty }.joined(separator: "\u{a0}· ") }
}

/// A surface that lifts one topic off the background.
struct Card: ViewModifier {
    var highlight: Color?

    func body(content: Content) -> some View {
        content
            .padding(Space.inset)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: Radius.card))
            .overlay {
                RoundedRectangle(cornerRadius: Radius.card)
                    .strokeBorder(highlight?.opacity(0.6) ?? .primary.opacity(0.08))
            }
    }
}

extension View {
    func card(highlight: Color? = nil) -> some View {
        modifier(Card(highlight: highlight))
    }
}

/// Stands for a device: coloured for the user's own ones, pale while away.
struct DeviceBadge: View {
    let device: Device
    @ScaledMetric(relativeTo: .body) private var size = 30

    var body: some View {
        Group {
            if let symbol { Image(systemName: symbol) } else { Text(device.name.prefix(1).uppercased()).font(.headline) }
        }
            .foregroundStyle(device.trusted ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
            .frame(width: size, height: size)
            .background(device.trusted ? AnyShapeStyle(.accentFill) : AnyShapeStyle(.quaternary), in: .rect(cornerRadius: Radius.badge))
            .opacity(device.online ? 1 : 0.45)
            .accessibilityHidden(true)
    }

    /// Devices do not say what they are, but their names often do.
    private var symbol: String? {
        let name = device.name.lowercased()
        let kinds = [
            ("iphone", "iphone"), ("ipad", "ipad"), ("macbook", "laptopcomputer"), ("imac", "desktopcomputer"),
            ("mac mini", "macmini"), ("mac studio", "macstudio"), ("mac pro", "macpro.gen3"), ("mac", "desktopcomputer"),
            ("laptop", "laptopcomputer"), ("thinkpad", "laptopcomputer"), ("surface", "laptopcomputer"), ("desktop", "pc"),
            ("tablet", "ipad.landscape"), ("pixel", "smartphone"), ("galaxy", "smartphone"), ("phone", "smartphone"),
        ]
        return kinds.first { name.contains($0.0) }?.1
    }
}

extension String {
    /// A code that is easy to read aloud, and never split between two lines.
    var inGroups: String { "\(prefix(3))\u{a0}\(dropFirst(3))" }
}

/// The code that two people compare.
struct CodeText: View {
    let code: String

    var body: some View {
        Text(code.inGroups)
            .font(.system(.title, design: .monospaced, weight: .semibold))
            .textSelection(.enabled)
            .accessibilityLabel(code.map(String.init).joined(separator: " "))
    }
}

/// An icon and a sentence about something that needs attention.
struct Notice: View {
    let text: String
    var symbol = "exclamationmark.triangle.fill"
    var color = Color.warning

    var body: some View {
        Label {
            Text(text).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: symbol).foregroundStyle(color)
        }
        .font(.callout)
        .accessibilityElement(children: .combine)
    }
}
