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

    static func ask() {
        AVAudioApplication.requestRecordPermission { _ in }
    }

    /// What `microphone` answers in `Engine.h`.
    static func take(_ isOn: Bool) -> Int32 {
        let session = AVAudioSession.sharedInstance()
        do {
            guard isOn else {
                // What was playing can go on.
                try session.setActive(false, options: .notifyOthersOnDeactivation)
                return 0
            }
            guard isAllowed == true else { return 1 }
            // Music goes on, and it also listens through headphones.
            try session.setCategory(.playAndRecord, options: [.mixWithOthers, .allowBluetoothHFP, .defaultToSpeaker])
            try session.setActive(true)
            return 0
        } catch {
            return 2
        }
    }
}
