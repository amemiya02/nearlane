import AVFoundation
import SwiftUI
import VisionKit

/// Looks for the code of another device.
struct ScannerView: View {
    let onFind: (String) -> Void
    @State private var isAllowed: Bool?

    var body: some View {
        Group {
            if !DataScannerViewController.isSupported {
                EmptyView()
            } else if isAllowed == false {
                Notice(text: Words.pairCameraDenied, symbol: "video.slash")
            } else {
                ZStack {
                    Color.black
                    if isAllowed == true { Scanner(onFind: onFind) }
                }
                .frame(height: 260)
                .clipShape(.rect(cornerRadius: Radius.card))
                .accessibilityLabel(Words.pairScan)
                Text(Words.pairScanHint).font(.callout).foregroundStyle(.secondary)
            }
        }
        .task {
            if DataScannerViewController.isSupported { isAllowed = await AVCaptureDevice.requestAccess(for: .video) }
        }
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let onFind: (String) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(onFind: onFind) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])], isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        try? scanner.startScanning()
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
    }

    final class Coordinator: DataScannerViewControllerDelegate {
        private let onFind: (String) -> Void
        /// It stays in sight for a while. If it was refused, another one may follow.
        private var last: String?

        init(onFind: @escaping (String) -> Void) { self.onFind = onFind }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for case .barcode(let code) in items {
                guard let link = code.payloadStringValue, link != last, link.hasPrefix("nearlane:") else { continue }
                last = link
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                onFind(link)
            }
        }
    }
}
