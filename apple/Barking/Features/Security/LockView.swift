import BarkingKit
import SwiftUI

/// The full-screen cover (spec §6.1). Locked: the samoyed tile with its padlock,
/// "Unlock" and a discreet "Erase Barking" that needs no Face ID, so that it
/// works under duress without reading anything (§6.2). Not locked but not
/// active (the app switcher, a system sheet): the samoyed alone.
struct LockView: View {
    @Environment(LockController.self) private var lock

    var body: some View {
        VStack(spacing: 20) {
            Spacer()
            LockedSamoyed()
            if lock.locked {
                ScreenTitle("Barking is locked", size: 22)
                    .multilineTextAlignment(.center)
                PrimaryButton("Unlock") { Task { await lock.promptIfLocked() } }
                .padding(.horizontal, 24)
                .accessibilityIdentifier("lock.unlock")
            }
            Spacer()
            if lock.locked {
                EraseBarkingControl(identifier: "lock.erase")
                    .padding(.horizontal, 24)
                    .padding(.bottom, 24)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.surface.ignoresSafeArea())
        .task(id: lock.locked) {
            #if BARKING_DEV
            if ProcessInfo.processInfo.arguments.contains("-BarkingUITestNoAutoUnlock") { return }
            #endif
            await lock.promptIfLocked()
        }
    }
}
