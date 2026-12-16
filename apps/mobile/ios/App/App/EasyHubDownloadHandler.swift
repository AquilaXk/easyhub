import Capacitor
import UIKit
import WebKit

/// Saves a WebKit download to a private temp folder and presents the share
/// sheet (which offers "Save to Files"). The page's own blob downloads go
/// through the `fileSave*` bridge instead; this catches what skips it.
/// Built in the App target on macOS: unsigned generic iOS device build with
/// Xcode 27.3, 2026-12-16.
@available(iOS 14.5, *)
final class EasyHubDownloadHandler: NSObject, WKDownloadDelegate {
    static let shared = EasyHubDownloadHandler()
    private var files: [ObjectIdentifier: URL] = [:]

    func attach(_ download: WKDownload) {
        download.delegate = self
    }

    func download(
        _ download: WKDownload,
        decideDestinationUsing response: URLResponse,
        suggestedFilename: String,
        completionHandler: @escaping (URL?) -> Void
    ) {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("easyhub-download-\(UUID().uuidString)", isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        } catch {
            completionHandler(nil)
            return
        }
        let file = folder.appendingPathComponent(EasyHubFileSave.sanitize(suggestedFilename))
        files[ObjectIdentifier(download)] = file
        completionHandler(file)
    }

    func downloadDidFinish(_ download: WKDownload) {
        guard let file = files.removeValue(forKey: ObjectIdentifier(download)) else { return }
        DispatchQueue.main.async { Self.present(file) }
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        guard let file = files.removeValue(forKey: ObjectIdentifier(download)) else { return }
        try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
    }

    private static func present(_ file: URL) {
        let folder = file.deletingLastPathComponent()
        guard let controller = EasyHubNativeBridge.shared.viewController else {
            try? FileManager.default.removeItem(at: folder)
            return
        }
        let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
        sheet.completionWithItemsHandler = { _, _, _, _ in try? FileManager.default.removeItem(at: folder) }
        if let popover = sheet.popoverPresentationController {
            popover.sourceView = controller.view
            popover.sourceRect = CGRect(x: controller.view.bounds.midX, y: controller.view.bounds.midY, width: 0, height: 0)
            popover.permittedArrowDirections = []
        }
        var top: UIViewController = controller
        while let next = top.presentedViewController { top = next }
        top.present(sheet, animated: true)
    }
}
