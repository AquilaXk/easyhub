package io.easyhub.app;

import com.google.firebase.messaging.FirebaseMessagingService;
import com.google.firebase.messaging.RemoteMessage;
import java.nio.charset.StandardCharsets;
import java.security.PrivateKey;
import org.json.JSONObject;

/**
 * FCM data messages: `mx` is decrypted here (easyhub-native-push-v1) and shown
 * as a local notification. Nothing readable ever crosses FCM.
 */
public class EasyHubMessagingService extends FirebaseMessagingService {
  @Override
  public void onNewToken(String token) {
    EasyHubPushStore.setToken(this, token);
    EasyHubNativeHost.notifyWeb();
  }

  @Override
  public void onMessageReceived(RemoteMessage message) {
    String mx = message.getData().get("mx");
    if (mx == null || mx.isEmpty()) return;
    try {
      JSONObject envelope =
          new JSONObject(new String(NativePushCrypto.base64UrlDecode(mx), StandardCharsets.UTF_8));
      if (envelope.optInt("v") != 1) throw new IllegalArgumentException("version");
      PrivateKey key = EasyHubKeys.privateKey(this);
      byte[] plain =
          NativePushCrypto.decrypt(
              key,
              NativePushCrypto.base64UrlDecode(envelope.getString("epk")),
              NativePushCrypto.base64UrlDecode(envelope.getString("iv")),
              NativePushCrypto.base64UrlDecode(envelope.getString("ct")));
      JSONObject content = new JSONObject(new String(plain, StandardCharsets.UTF_8));
      String hostId = content.optString("hostId", "");
      // Hide notifications arriving for a PC the user explicitly forgot on this phone.
      if (EasyHubPushStore.isHostForgotten(this, hostId)) return;
      EasyHubNotifications.show(
          this,
          content.getString("title"),
          content.getString("body"),
          content.getString("sessionId"),
          content.optString("reason", ""),
          content.optString("approvalId", ""),
          // Only `true` offers Allow: the PC's card allows this approval once with a bare Enter.
          content.optBoolean("allowOnce", false),
          // Originating host (device id), set by the desktop inside the encrypted payload.
          hostId);
    } catch (Exception e) {
      // Undecryptable (stale key after reinstall, tampering): say so without content.
      EasyHubNotifications.show(
          this, "EasyHub", "Open EasyHub to see new activity.", "easyhub-generic", "", "", false, "");
    }
  }
}
