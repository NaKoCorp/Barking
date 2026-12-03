import SwiftUI

/// A loaded clip in a sheet (spec §7.1, §9.2), at its own shape: in the
/// message sheet it plays muted; in the media sheet's detail it starts
/// with its sound (`startsWithSound`: opening it was the choice). Its
/// speaker button gives or cuts the sound, taken from the conversation's
/// clip (`ClipAudio.sheetID`), and the sound stops when it goes. Still
/// (Reduce Motion, autoplay off), a Play button starts it, muted in the
/// message sheet, as in the bubble.
struct SheetClip: View {
    let bytes: Data
    /// The provider's title, for VoiceOver.
    let title: String
    /// Width over height, as `MediaBubble.ratio` gives it.
    let ratio: CGFloat
    /// The media sheet's detail: sound on as soon as it moves.
    var startsWithSound = false
    @Environment(ClipAudio.self) private var audio: ClipAudio?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityPlayAnimatedImages) private var playAnimatedImages
    @Environment(\.locale) private var locale
    /// Started by its Play button while it would be still.
    @State private var playing = false

    private var sounding: Bool { audio?.sounding == ClipAudio.sheetID }

    private var still: Bool {
        !MediaPlayer.plays(reduceMotion: reduceMotion || !playAnimatedImages,
                           videoAutoplay: UIAccessibility.isVideoAutoplayEnabled)
    }

    private var moving: Bool { !still || playing }

    var body: some View {
        Color.surfaceAlt
            .aspectRatio(ratio, contentMode: .fit)
            .overlay { MediaPlayer(data: bytes, play: playing, sound: sounding) }
            .clipShape(.rect(cornerRadius: Radius.card))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: MediaBubble.spokenLabel(kind: .clip, title: title,
                                                                       bundle: .strings(for: locale), locale: locale)))
            .overlay {
                if !moving {
                    Button {
                        playing = true
                        if startsWithSound { audio?.turnOn(ClipAudio.sheetID, explicit: true) }
                    } label: {
                        Image(systemName: "play.fill").font(.bSymbol(18, relativeTo: .body))
                            .foregroundStyle(Color.white)
                            .frame(width: 44, height: 44)
                            .background(Color.black.opacity(0.45), in: .circle)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text("Play"))
                    .accessibilityHint(Text(MediaBubble.playHint(.clip)))
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if moving {
                    Button {
                        if sounding {
                            audio?.turnOff(ClipAudio.sheetID)
                        } else {
                            audio?.turnOn(ClipAudio.sheetID, explicit: true)
                        }
                    } label: {
                        Image(systemName: sounding ? "speaker.wave.2" : "speaker.slash")
                            .font(.bSymbol(18, relativeTo: .body))
                            .foregroundStyle(Color.white)
                            .frame(width: 36, height: 36)
                            .background(Color.black.opacity(0.45), in: .circle)
                            .frame(width: 44, height: 44)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .padding(Space.s1)
                    .accessibilityLabel(sounding ? Text("Turn sound off") : Text("Turn sound on"))
                    .accessibilityIdentifier("sheet.clipSound")
                }
            }
            .onAppear { if startsWithSound, moving { audio?.turnOn(ClipAudio.sheetID, explicit: true) } }
            .onDisappear { audio?.turnOff(ClipAudio.sheetID) }
    }
}
