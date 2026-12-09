import SwiftUI

/// The app's one motion curve (spec partie H "Mouvement", UI review U-40):
/// an ease-out of 150 to 250 ms, for state changes only. Callers read
/// `accessibilityReduceMotion` and pass it to `gated`, which drops the
/// animation when Reduce Motion is on: the change then happens at once.
/// No curve is spelled anywhere else (`DesignSystemTests.testMotionHasOneCurve`).
enum Motion {
    /// A state answering a touch: a check appearing, a line of feedback.
    static let feedback: Animation = .easeOut(duration: 0.18)
    /// Something entering the screen: a banner, a result line, a bubble.
    static let enter: Animation = .easeOut(duration: 0.25)
    /// The one documented exception to 150–250 ms: a bubble's jump-to
    /// highlight fading out (1.5 s out, at once in). It is not a state
    /// change but a pointer that lets go; gated like the others.
    static let highlight: Animation = .easeOut(duration: 1.5)

    /// A fade that stays under Reduce Motion (an opacity change does not
    /// move anything): the viewer and the preview sheet fading in instead
    /// of sliding, the viewer's bars. Dropped only in UI tests.
    static var fade: Animation? { gated(feedback, reduceMotion: false) }

    /// The transaction a full-screen cover (the viewer, the preview sheet)
    /// opens or closes in: under Reduce Motion it does not slide, and its
    /// content fades in (`fade`) instead (C#18).
    static func cover(reduceMotion: Bool) -> Transaction {
        var transaction = Transaction()
        transaction.disablesAnimations = reduceMotion || testsOff
        return transaction
    }

    /// `-BarkingUITestNoAnimations` (DEV builds): no animation anywhere.
    /// Read here, not from the app's `UITestFlags`, so that the share
    /// extension compiles this file too; `UITestFlags.noAnimations` reads it.
    static var testsOff: Bool {
        #if BARKING_DEV
        ProcessInfo.processInfo.arguments.contains("-BarkingUITestNoAnimations")
        #else
        false
        #endif
    }

    static func gated(_ animation: Animation, reduceMotion: Bool) -> Animation? {
        reduceMotion || testsOff ? nil : animation
    }
}

extension View {
    /// `animation(_:value:)` that honours Reduce Motion.
    func barkingAnimation<V: Equatable>(_ animation: Animation, value: V) -> some View {
        modifier(GatedAnimation(animation: animation, value: value))
    }
}

private struct GatedAnimation<V: Equatable>: ViewModifier {
    let animation: Animation
    let value: V
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.animation(Motion.gated(animation, reduceMotion: reduceMotion), value: value)
    }
}
