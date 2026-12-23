import BarkingKit
import SwiftUI

/// The full-screen cover (spec §6.1). Locked: Blanche with her padlock,
/// "Unlock" and a discreet "Erase Barking" that needs no Face ID, so that it
/// works under duress without reading anything (§6.2). Not locked but not
/// active (the app switcher, a system sheet): Blanche alone.
struct LockView: View {
    @Environment(LockController.self) private var lock

    var body: some View {
        LockCover(locked: lock.locked) { Task { await lock.promptIfLocked() } }
            .task(id: lock.locked) {
                #if BARKING_DEV
                if ProcessInfo.processInfo.arguments.contains("-BarkingUITestNoAutoUnlock") { return }
                #endif
                await lock.promptIfLocked()
            }
    }
}

/// What the cover draws; it asks for nothing by itself.
struct LockCover: View {
    let locked: Bool
    let unlock: () -> Void

    var body: some View {
        VStack(spacing: 20) {
            Spacer()
            LockedBlanche(titled: locked)
            if locked {
                ScreenTitle("Barking is locked", size: 22)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 24)
                PrimaryButton("Unlock", action: unlock)
                    .padding(.horizontal, 24)
                    .accessibilityIdentifier("lock.unlock")
            }
            Spacer()
            if locked {
                EraseBarkingControl(identifier: "lock.erase")
                    .padding(.horizontal, 24)
                    .padding(.bottom, 24)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.surface.ignoresSafeArea())
    }
}
