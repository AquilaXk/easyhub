import Capacitor
import UIKit
import UserNotifications
import WebKit

/// Top-level navigation is limited to the bundled pairing screen and the saved
/// relay origins; any other http(s) link opens in Safari. Everything else is
/// forwarded to Capacitor's own navigation delegate.
final class EasyHubNavigationDelegate: NSObject, WKNavigationDelegate {
    private let inner: WKNavigationDelegate

    init(inner: WKNavigationDelegate) {
        self.inner = inner
    }

    override func responds(to aSelector: Selector!) -> Bool {
        super.responds(to: aSelector) || inner.responds(to: aSelector)
    }

    override func forwardingTarget(for aSelector: Selector!) -> Any? {
        inner.responds(to: aSelector) ? inner : super.forwardingTarget(for: aSelector)
    }

    /// A new page replaced the old one: its pending native downloads go with it.
    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        EasyHubFileSave.shared.abortAll(for: webView)
        if let url = webView.url,
           let origin = EasyHubOriginPolicy.origin(of: url),
           EasyHubOriginPolicy.bundled.contains(origin) {
            (EasyHubNativeBridge.shared.viewController as? EasyHubViewController)?.applyPickerThemeBacking()
        }
        inner.webView?(webView, didCommit: navigation)
    }

    /// Re-notify the web app once a page finishes loading so cold-launch notification
    /// taps and Allow/Deny actions dispatch reliably to the target chat.
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if EasyHubPendingActions.hasPending() {
            EasyHubNativeBridge.shared.notifyWeb()
        }
        inner.webView?(webView, didFinish: navigation)
    }

    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
    ) {
        let topLevel = navigationAction.targetFrame == nil || navigationAction.targetFrame?.isMainFrame == true
        guard topLevel, let url = navigationAction.request.url else {
            // Frames inside a page are not top-level navigation (and get no bridge).
            inner.webView?(webView, decidePolicyFor: navigationAction, decisionHandler: decisionHandler)
                ?? decisionHandler(.allow)
            return
        }
        // `<a download>` and blob:/data: links used to be cancelled here (so the
        // download vanished); WebKit downloads them and EasyHubDownloadHandler
        // presents the share sheet. blob:/data: have no origin of their own, so
        // the page that started them must be an allowed one.
        if #available(iOS 14.5, *), navigationAction.shouldPerformDownload {
            let source = EasyHubOriginPolicy.origin(of: navigationAction.sourceFrame.securityOrigin)
            let local = url.scheme == "blob" || url.scheme == "data"
            if local ? EasyHubOriginPolicy.isAllowed(source) : EasyHubOriginPolicy.isAllowed(url: url) {
                decisionHandler(.download)
                return
            }
        }
        if url.scheme == "about" || EasyHubOriginPolicy.isAllowed(url: url) {
            decisionHandler(.allow)
            return
        }
        if url.scheme == "https" || url.scheme == "http" {
            DispatchQueue.main.async { UIApplication.shared.open(url, options: [:], completionHandler: nil) }
        }
        decisionHandler(.cancel)
    }

    /// A response the WebView cannot show, or an attachment, from an allowed
    /// origin is downloaded instead of dropped.
    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationResponse: WKNavigationResponse,
        decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void
    ) {
        if #available(iOS 14.5, *), navigationResponse.isForMainFrame,
           let url = navigationResponse.response.url, EasyHubOriginPolicy.isAllowed(url: url) {
            let disposition = (navigationResponse.response as? HTTPURLResponse)?
                .value(forHTTPHeaderField: "Content-Disposition")?.lowercased() ?? ""
            if !navigationResponse.canShowMIMEType || disposition.hasPrefix("attachment") {
                decisionHandler(.download)
                return
            }
        }
        inner.webView?(webView, decidePolicyFor: navigationResponse, decisionHandler: decisionHandler)
            ?? decisionHandler(.allow)
    }

    @available(iOS 14.5, *)
    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
        EasyHubDownloadHandler.shared.attach(download)
    }

    @available(iOS 14.5, *)
    func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) {
        EasyHubDownloadHandler.shared.attach(download)
    }
}

/// `window.easyhubNative` for the bundled pairing screen and paired relay
/// origins only (shared/native-app.ts): a WKUserScript defines the object where
/// the page origin is allowed, and the reply-capable message handler re-checks
/// the calling frame (main frame, allowed origin) on every call. This also
/// owns the notification-center delegate: taps and Allow / Deny are parked via
/// `EasyHubPendingActions` and the web app is told with `easyhubnativepush`.
final class EasyHubNativeBridge: NSObject, WKScriptMessageHandlerWithReply, UNUserNotificationCenterDelegate {
    static let shared = EasyHubNativeBridge()
    static let handlerName = "easyhubNative"
    /// Deny and Allow: an approval the PC's card allows once with a bare Enter (`allowOnce`).
    static let approvalCategory = "EASYHUB_APPROVAL"
    /// Deny alone: any other approval opens the app on it to be decided there.
    static let approvalDenyCategory = "EASYHUB_APPROVAL_DENY"
    private static let labelsKey = "easyhub.notification.labels"
    private static let tokenKey = "easyhub.apns.token"

    weak var viewController: CAPBridgeViewController?

    // MARK: - Wiring

    func userScript() -> WKUserScript {
        let version = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? ""
        let allowed = Array(EasyHubOriginPolicy.bundled) + EasyHubOriginPolicy.saved
        let source = """
        (function () {
          if (window.easyhubNative || \(Self.jsList(allowed)).indexOf(window.location.origin) < 0) return;
          var post = function (method, args) {
            return window.webkit.messageHandlers.\(Self.handlerName).postMessage({ method: method, args: args || {} });
          };
          Object.defineProperty(window, 'easyhubNative', {
            value: Object.freeze({ platform: 'ios', version: \(Self.jsString(version)), call: post }),
            enumerable: false
          });
        })();
        """
        return WKUserScript(source: source, injectionTime: .atDocumentStart, forMainFrameOnly: true)
    }

    private static func jsString(_ value: String) -> String {
        let data = try? JSONSerialization.data(withJSONObject: [value])
        let array = data.flatMap { String(data: $0, encoding: .utf8) } ?? "[\"\"]"
        return String(array.dropFirst().dropLast())
    }

    private static func jsList(_ values: [String]) -> String {
        let data = try? JSONSerialization.data(withJSONObject: values)
        return data.flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
    }

    private weak var contentController: WKUserContentController?

    func install(on configuration: WKWebViewConfiguration) {
        contentController = configuration.userContentController
        configuration.userContentController.addUserScript(userScript())
        configuration.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: Self.handlerName)
    }

    /// A newly paired host needs the bridge on its page in this very launch.
    /// WebKit cannot remove one user script, so the refreshed list is added as
    /// another idempotent script; a forgotten host keeps a stale script but is
    /// refused navigation and every call (see `EasyHubOriginPolicy`).
    private func refreshUserScript() {
        DispatchQueue.main.async { [weak self] in
            guard let self, let controller = self.contentController else { return }
            controller.addUserScript(self.userScript())
        }
    }

    /// Called from AppDelegate at launch, before any notification response is delivered.
    func configureNotifications() {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        registerCategories()
        // Keep the token fresh on every launch once the user has allowed alerts.
        refreshRegistration()
        // Coming back from Settings: the permission may have changed there.
        NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            self?.refreshRegistration()
            self?.notifyWeb()
        }
    }

    /// The approval actions in the card's order and words (거절 · 한 번만 허용), in the
    /// web app's language once it said them (setNotificationLabels).
    private func registerCategories() {
        let labels = UserDefaults.standard.dictionary(forKey: Self.labelsKey) as? [String: String] ?? [:]
        let deny = UNNotificationAction(identifier: "deny", title: labels["deny"] ?? "Deny", options: [.foreground])
        let allow = UNNotificationAction(
            identifier: "allow", title: labels["allowOnce"] ?? "Allow just once", options: [.foreground])
        UNUserNotificationCenter.current().setNotificationCategories([
            UNNotificationCategory(
                identifier: Self.approvalCategory, actions: [deny, allow], intentIdentifiers: [], options: []),
            UNNotificationCategory(
                identifier: Self.approvalDenyCategory, actions: [deny], intentIdentifiers: [], options: []),
        ])
    }

    /// False (nothing kept) when either label is missing.
    private func setNotificationLabels(_ args: [String: Any]?) -> Bool {
        let label = { (value: Any?) -> String in
            // UNNotificationAction documents no title limit; the system shortens one that does not fit.
            ((value as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let deny = label(args?["deny"])
        let allowOnce = label(args?["allowOnce"])
        guard !deny.isEmpty, !allowOnce.isEmpty else { return false }
        UserDefaults.standard.set(["deny": deny, "allowOnce": allowOnce], forKey: Self.labelsKey)
        registerCategories()
        return true
    }

    private func refreshRegistration() {
        UNUserNotificationCenter.current().getNotificationSettings { settings in
            if settings.authorizationStatus == .authorized || settings.authorizationStatus == .provisional {
                DispatchQueue.main.async { UIApplication.shared.registerForRemoteNotifications() }
            }
        }
    }

    /// This app's notification settings (iOS 16+), else the app's settings page.
    private func openNotificationSettings(_ done: @escaping (Bool) -> Void) {
        DispatchQueue.main.async {
            let target: String
            if #available(iOS 16.0, *) {
                target = UIApplication.openNotificationSettingsURLString
            } else {
                target = UIApplication.openSettingsURLString
            }
            guard let url = URL(string: target) else { return done(false) }
            UIApplication.shared.open(url, options: [:]) { done($0) }
        }
    }

    // MARK: - APNs token

    func didRegister(deviceToken: Data) {
        let hex = deviceToken.map { String(format: "%02x", $0) }.joined()
        UserDefaults.standard.set(hex, forKey: Self.tokenKey)
        notifyWeb()
    }

    func notifyWeb() {
        DispatchQueue.main.async { [weak self] in
            self?.viewController?.webView?.evaluateJavaScript(
                "window.dispatchEvent(new Event('easyhubnativepush'))", completionHandler: nil)
        }
    }

    private var wasBackgrounded = false

    func onSceneForeground() {
        guard wasBackgrounded else { return }
        wasBackgrounded = false
        DispatchQueue.main.async { [weak self] in
            self?.viewController?.webView?.evaluateJavaScript(
                "window.dispatchEvent(new Event('easyhubnativeforeground'))", completionHandler: nil)
        }
    }

    func onSceneBackground() {
        wasBackgrounded = true
        DispatchQueue.main.async { [weak self] in
            self?.viewController?.webView?.evaluateJavaScript(
                "window.dispatchEvent(new Event('easyhubnativebackground'))", completionHandler: nil)
        }
    }

    private func forgetHost(_ hostId: String, origin: String, purgeOrigin: Bool) {
        guard !hostId.isEmpty else { return }
        EasyHubKeychain.forgetHost(hostId)
        EasyHubPendingActions.clear(hostId: hostId)
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { notifications in
            let ids = notifications
                .filter { ($0.request.content.userInfo["mxHostId"] as? String) == hostId }
                .map { $0.request.identifier }
            if !ids.isEmpty {
                center.removeDeliveredNotifications(withIdentifiers: ids)
            }
        }
        guard purgeOrigin, !origin.isEmpty else { return }
        let sanitized = EasyHubOriginPolicy.sanitize([origin])
        guard let safeOrigin = sanitized.first,
              !EasyHubOriginPolicy.bundled.contains(safeOrigin),
              let host = URL(string: safeOrigin)?.host?.lowercased(),
              !host.isEmpty
        else { return }
        DispatchQueue.main.async {
            let store = WKWebsiteDataStore.default()
            let types = WKWebsiteDataStore.allWebsiteDataTypes()
            store.fetchDataRecords(ofTypes: types) { records in
                let matching = records.filter { $0.displayName.lowercased() == host }
                guard !matching.isEmpty else { return }
                store.removeData(ofTypes: types, for: matching) {}
            }
        }
    }

    // MARK: - JS calls

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage,
        replyHandler: @escaping (Any?, String?) -> Void
    ) {
        // Only the main frame of an allowed origin gets an answer.
        guard message.frameInfo.isMainFrame,
              let origin = EasyHubOriginPolicy.origin(of: message.frameInfo.securityOrigin),
              EasyHubOriginPolicy.isAllowed(origin)
        else {
            replyHandler(NSNull(), nil)
            return
        }
        let body = message.body as? [String: Any]
        let method = body?["method"] as? String ?? ""
        switch method {
        case "setAllowedOrigins":
            // Only the bundled pairing screen may widen what can load.
            guard EasyHubOriginPolicy.bundled.contains(origin) else {
                replyHandler(false, nil)
                return
            }
            let args = body?["args"] as? [String: Any]
            EasyHubOriginPolicy.save(args?["origins"] as? [Any] ?? [])
            refreshUserScript()
            replyHandler(true, nil)
        case "getPushState":
            pushState { replyHandler($0, nil) }
        case "requestPush":
            requestPush { replyHandler($0, nil) }
        case "openNotificationSettings":
            openNotificationSettings { replyHandler($0, nil) }
        case "setNotificationLabels":
            replyHandler(setNotificationLabels(body?["args"] as? [String: Any]), nil)
        case "peekPendingActions":
            let args = body?["args"] as? [String: Any]
            replyHandler(EasyHubPendingActions.peek(hostId: args?["hostId"] as? String ?? ""), nil)
        case "ackPendingAction":
            let args = body?["args"] as? [String: Any]
            EasyHubPendingActions.ack(id: args?["id"] as? String ?? "")
            replyHandler(true, nil)
        case "openHostPicker":
            openHostPicker()
            replyHandler(true, nil)
        case "forgetHost":
            // Only the bundled pairing screen may forget a saved PC or purge relay origin data.
            guard EasyHubOriginPolicy.bundled.contains(origin) else {
                replyHandler(false, nil)
                return
            }
            let args = body?["args"] as? [String: Any]
            forgetHost(
                args?["hostId"] as? String ?? "",
                origin: args?["origin"] as? String ?? "",
                purgeOrigin: args?["purgeOrigin"] as? Bool ?? false
            )
            replyHandler(true, nil)
        case "clearForgottenHost":
            // Only the bundled pairing screen may re-enable pushes for a re-paired PC.
            guard EasyHubOriginPolicy.bundled.contains(origin) else {
                replyHandler(false, nil)
                return
            }
            let args = body?["args"] as? [String: Any]
            EasyHubKeychain.clearForgottenHost(args?["hostId"] as? String ?? "")
            replyHandler(true, nil)
        case "getNativeCapabilities":
            replyHandler(["fileSave": 1], nil)
        case "fileSaveBegin":
            let args = body?["args"] as? [String: Any]
            EasyHubFileSave.shared.begin(owner: message.webView, args: args) { replyHandler($0, nil) }
        case "fileSaveWrite":
            let args = body?["args"] as? [String: Any]
            EasyHubFileSave.shared.write(owner: message.webView, args: args) { replyHandler($0, nil) }
        case "fileSaveFinish":
            let args = body?["args"] as? [String: Any]
            EasyHubFileSave.shared.finish(owner: message.webView, args: args) { replyHandler($0, nil) }
        case "fileSaveAbort":
            let args = body?["args"] as? [String: Any]
            EasyHubFileSave.shared.abort(owner: message.webView, args: args) { replyHandler($0, nil) }
        case "fileSaveShare":
            let args = body?["args"] as? [String: Any]
            EasyHubFileSave.shared.share(owner: message.webView, args: args) { replyHandler($0, nil) }
        default:
            replyHandler(NSNull(), nil)
        }
    }

    private func pushState(_ done: @escaping ([String: Any]) -> Void) {
        UNUserNotificationCenter.current().getNotificationSettings { settings in
            let permission: String
            switch settings.authorizationStatus {
            case .notDetermined: permission = "prompt"
            case .denied: permission = "denied"
            default: permission = "granted"
            }
            // Development (Xcode/debug) builds get sandbox APNs tokens; TestFlight
            // and App Store builds (Release) get production ones.
            #if DEBUG
            let sandbox = true
            #else
            let sandbox = false
            #endif
            done([
                "platform": "apns",
                "token": UserDefaults.standard.string(forKey: Self.tokenKey) ?? "",
                "publicKey": EasyHubKeychain.publicKey(),
                "permission": permission,
                "sandbox": sandbox,
            ])
        }
    }

    private func requestPush(_ done: @escaping ([String: Any]) -> Void) {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) { granted, _ in
            if granted {
                DispatchQueue.main.async { UIApplication.shared.registerForRemoteNotifications() }
            }
            self.notifyWeb()
            self.pushState(done)
        }
    }

    private func openHostPicker() {
        DispatchQueue.main.async { [weak self] in
            guard let controller = self?.viewController,
                  let base = controller.bridge?.config.serverURL,
                  let url = URL(string: "/?manage=1", relativeTo: base)
            else { return }
            (controller as? EasyHubViewController)?.applyPickerThemeBacking()
            controller.webView?.load(URLRequest(url: url))
        }
    }

    // MARK: - UNUserNotificationCenterDelegate

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .list, .sound])
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        handleNotificationResponse(response)
        completionHandler()
    }

    /// Parks a tapped notification or Allow/Deny action and dispatches it to the web app.
    func handleNotificationResponse(_ response: UNNotificationResponse) {
        let info = response.notification.request.content.userInfo
        guard let sessionId = info["mxSessionId"] as? String, !sessionId.isEmpty else { return }
        let action: String
        switch response.actionIdentifier {
        case "allow": action = "allow"
        case "deny": action = "deny"
        case UNNotificationDismissActionIdentifier: return
        default: action = "open"
        }
        EasyHubPendingActions.park(
            id: response.notification.request.identifier + ":" + response.actionIdentifier,
            action: action,
            sessionId: sessionId,
            approvalId: info["mxApprovalId"] as? String,
            hostId: info["mxHostId"] as? String
        )
        notifyWeb()
    }
}
