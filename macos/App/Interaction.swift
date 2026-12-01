import AppKit
import SwiftUI

// Small interaction details shared by every screen and theme.

/// A soft fill behind a row while the pointer is over it.
private struct RowHover: ViewModifier {
    let radius: CGFloat
    let enabled: Bool
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .background(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .fill(Palette.text.opacity(enabled && hovering ? 0.045 : 0))
            )
            .onHover { hovering = $0 }
            .animation(.easeOut(duration: 0.1), value: hovering)
    }
}

/// A light wash over a control that already has its own background, such as a menu pill.
private struct HoverWash: ViewModifier {
    let radius: CGFloat
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .fill(Palette.text.opacity(hovering ? 0.05 : 0))
                    .allowsHitTesting(false)
            )
            .onHover { hovering = $0 }
            .animation(.easeOut(duration: 0.1), value: hovering)
    }
}

/// Lifts a clickable card a little on hover. No movement with Reduce Motion.
private struct HoverLift: ViewModifier {
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content
            .shadow(color: .black.opacity(hovering ? 0.08 : 0), radius: 10, y: 4)
            .offset(y: hovering && !reduceMotion ? -1 : 0)
            .onHover { hovering = $0 }
            .animation(.easeOut(duration: 0.16), value: hovering)
    }
}

/// The pointing-hand cursor for text that behaves like a link.
private struct PointerCursor: ViewModifier {
    @State private var pushed = false

    func body(content: Content) -> some View {
        content
            .onHover { inside in
                if inside, !pushed {
                    NSCursor.pointingHand.push()
                    pushed = true
                } else if !inside, pushed {
                    NSCursor.pop()
                    pushed = false
                }
            }
            .onDisappear {
                if pushed {
                    NSCursor.pop()
                    pushed = false
                }
            }
    }
}

/// Digits that roll when the value changes, on macOS 14 and later.
private struct RollingDigits: ViewModifier {
    func body(content: Content) -> some View {
        if #available(macOS 14.0, *) {
            content.contentTransition(.numericText())
        } else {
            content
        }
    }
}

extension View {
    func rowHover(radius: CGFloat = 6, enabled: Bool = true) -> some View {
        modifier(RowHover(radius: radius, enabled: enabled))
    }

    func hoverLift() -> some View { modifier(HoverLift()) }

    func hoverWash(radius: CGFloat = 8) -> some View { modifier(HoverWash(radius: radius)) }

    func pointerCursor() -> some View { modifier(PointerCursor()) }

    func rollingDigits() -> some View { modifier(RollingDigits()) }
}
