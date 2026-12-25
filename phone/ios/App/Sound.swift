import AVFAudio

/// The sound of the phone, that the engine asks for when it is going to listen. It records by itself (`src/mac/audio.rs`).
enum Sound {
    /// Null: the person has not been asked yet.
    static var isAllowed: Bool? {
        switch AVAudioApplication.shared.recordPermission {
        case .granted: true
        case .denied: false
        default: nil
        }
    }

    static func ask() async { _ = await AVAudioApplication.requestRecordPermission() }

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
            // Music goes on, and it also listens through headphones.
            try session.setCategory(.playAndRecord, options: [.mixWithOthers, .allowBluetoothHFP, .defaultToSpeaker])
            try session.setActive(true)
            return true
        } catch {
            return false
        }
    }
}
