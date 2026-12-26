import AVFoundation
import SwiftUI
import VisionKit

/// The page with the camera, that goes away by itself once it has seen the code of an agent.
struct ScannerView: View {
    let found: (Invitation) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Scanner { text in
                guard let invitation = Invitation(text) else { return }
                found(invitation)
                dismiss()
            }
            .ignoresSafeArea(edges: .bottom)
            .navigationTitle("The QR code of your agent")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

/// The camera, that says what is in each QR code that it sees.
struct Scanner: UIViewControllerRepresentable {
    let seen: (String) -> Void

    /// Not in a simulator.
    static var isThere: Bool { DataScannerViewController.isSupported }

    /// Asks the person the first time.
    static func isAllowed() async -> Bool { await AVCaptureDevice.requestAccess(for: .video) }

    func makeCoordinator() -> Coordinator { Coordinator(seen: seen) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let camera = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])], isHighlightingEnabled: true)
        camera.delegate = context.coordinator
        return camera
    }

    func updateUIViewController(_ camera: DataScannerViewController, context: Context) { try? camera.startScanning() }

    static func dismantleUIViewController(_ camera: DataScannerViewController, coordinator: Coordinator) { camera.stopScanning() }

    @MainActor final class Coordinator: DataScannerViewControllerDelegate {
        private let seen: (String) -> Void

        init(seen: @escaping (String) -> Void) { self.seen = seen }

        func dataScanner(_ camera: DataScannerViewController, didAdd new: [RecognizedItem], allItems: [RecognizedItem]) {
            for case .barcode(let code) in new { code.payloadStringValue.map(seen) }
        }
    }
}
