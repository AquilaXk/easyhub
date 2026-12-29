import Capacitor
import UIKit

/// iOS 27 UIScene lifecycle delegate: owns window scene connection, foreground/background
/// transitions, URL / Universal Link handoff, and cold-launch notification response delivery.
class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene,
        willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        if let response = connectionOptions.notificationResponse {
            EasyHubNativeBridge.shared.handleNotificationResponse(response)
        }
        if let urlContext = connectionOptions.urlContexts.first {
            _ = ApplicationDelegateProxy.shared.application(
                UIApplication.shared,
                open: urlContext.url,
                options: [:]
            )
        }
        for userActivity in connectionOptions.userActivities {
            _ = ApplicationDelegateProxy.shared.application(
                UIApplication.shared,
                continue: userActivity,
                restorationHandler: { _ in }
            )
        }
    }

    func scene(_ scene: UIScene, openURLContexts URLContexts: Set<UIOpenURLContext>) {
        guard let url = URLContexts.first?.url else { return }
        _ = ApplicationDelegateProxy.shared.application(UIApplication.shared, open: url, options: [:])
    }

    func scene(_ scene: UIScene, continue userActivity: NSUserActivity) {
        _ = ApplicationDelegateProxy.shared.application(
            UIApplication.shared,
            continue: userActivity,
            restorationHandler: { _ in }
        )
    }

    func sceneDidBecomeActive(_ scene: UIScene) {
        EasyHubNativeBridge.shared.onSceneForeground()
    }

    func sceneWillEnterForeground(_ scene: UIScene) {
        EasyHubNativeBridge.shared.onSceneForeground()
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        EasyHubNativeBridge.shared.onSceneBackground()
    }
}
