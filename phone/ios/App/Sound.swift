import AVFAudio
import Synchronization

/// The sound of the phone, that the engine asks for when it is going to listen. It records by itself (`src/mac/audio.rs`).
enum Sound {
    /// Whether the app is.
    static let isInFront = Atomic(false)

    /// Null: the person has not been asked yet.
    static var isAllowed: Bool? {
        switch AVAudioApplication.shared.recordPermission {
        case .granted: true
        case .denied: false
        default: nil
        }
    }

    static func ask() async { _ = await AVAudioApplication.requestRecordPermission() }

    /// Whether iOS gives it now, for whoever has to know before the engine does. It can take a moment.
    static func isGiven() async -> Bool { await ahead(true) }

    /// The engine is not going to have it after all.
    static func giveBack() async { _ = await ahead(false) }

    private static func ahead(_ isOn: Bool) async -> Bool {
        #if targetEnvironment(simulator)
        // The microphone there is that of the computer, and it is not opened just to know.
        return isAllowed == true
        #else
        return await withCheckedContinuation { done in DispatchQueue.global(qos: .userInitiated).async { done.resume(returning: take(isOn)) } }
        #endif
    }

    /// From here on it is for the engine, or no longer. False if iOS does not give it: the person has not allowed it, or a call has it.
    static func take(_ isOn: Bool) -> Bool {
        let session = AVAudioSession.sharedInstance()
        do {
            guard isOn else {
                // What was playing can go on.
                try session.setActive(false, options: .notifyOthersOnDeactivation)
                return true
            }
            guard isAllowed == true else { return false }
            // It also listens through headphones. Music goes on, but not if it is asked to listen from another app: iOS lets nobody begin there over
            // what others play.
            var how: AVAudioSession.CategoryOptions = [.allowBluetoothHFP, .defaultToSpeaker]
            if isInFront.load(ordering: .relaxed) { how.insert(.mixWithOthers) }
            try session.setCategory(.playAndRecord, options: how)
            try session.setActive(true)
            return true
        } catch {
            return false
        }
    }
}
