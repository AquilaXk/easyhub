package io.easyhub.app;

import android.Manifest;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Looper;
import android.provider.Settings;
import android.webkit.CookieManager;
import android.webkit.WebStorage;
import android.webkit.WebView;
import androidx.core.app.ActivityCompat;
import androidx.core.app.NotificationManagerCompat;
import androidx.core.content.ContextCompat;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebMessageCompat;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import com.google.firebase.FirebaseApp;
import com.google.firebase.messaging.FirebaseMessaging;
import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONObject;
import org.json.JSONTokener;

/**
 * `window.EasyHubNativeHost` (shared/native-app.ts reads it): an AndroidX WebMessageListener, so it
 * exists only in pages whose origin matches the rules (bundled pairing screen + saved relay
 * origins) and every message is checked again against that allow-list, main frame only. Anything
 * else gets nothing. Messages are JSON `{id, method, args}`; replies `{id, result}`. Slow work
 * (permission prompt, token fetch) finishes later and fires `easyhubnativepush`.
 */
public final class EasyHubNativeHost implements WebViewCompat.WebMessageListener {
  static final int PERMISSION_REQUEST = 4711;
  static final String NAME = "EasyHubNativeHost";
  static final String EVENT_BACKGROUND = "easyhubnativebackground";
  static final String EVENT_FOREGROUND = "easyhubnativeforeground";
  static final String EVENT_NETWORK = "easyhubnativenetwork";
  static final String EVENT_DICTATION = "easyhubnativedictation";
  private static WeakReference<EasyHubNativeHost> current = new WeakReference<>(null);

  private final MainActivity activity;
  private final EasyHubAppUpdater updater;
  private final EasyHubFileSave fileSave;
  private final EasyHubDictation dictation;
  private final EasyHubImagePaste imagePaste;
  private boolean backgrounded;
  // One token per loaded page: file-save handles belong to the page that began
  // them and die when the WebView navigates (touched on the UI thread only).
  private Object pageEpoch = new Object();

  EasyHubNativeHost(MainActivity activity) {
    this.activity = activity;
    this.updater = new EasyHubAppUpdater(activity, () -> dispatch("easyhubnativeupdate"));
    this.fileSave = new EasyHubFileSave(activity);
    this.dictation =
        new EasyHubDictation(
            activity,
            detail ->
                evaluate(
                    "window.dispatchEvent(new CustomEvent('"
                        + EVENT_DICTATION
                        + "',{detail:"
                        + detail
                        + "}))"));
    this.imagePaste = new EasyHubImagePaste(activity, this::evaluate);
    current = new WeakReference<>(this);
  }

  /**
   * The activity came back to the foreground (settings / installer closed, or returning from
   * background/lock).
   */
  void onResume() {
    updater.onResume();
    fileSave.onResume();
    if (backgrounded) {
      backgrounded = false;
      dispatch(EVENT_FOREGROUND);
    }
    // The notification permission may have changed in system settings.
    fireEvent();
  }

  /** The activity left the foreground: the updater's check timer stops and active dictation preserves partial audio. */
  void onPause() {
    updater.onPause();
    dictation.interrupt();
  }

  /**
   * The activity went to background or the screen locked: preserve any active dictation audio and
   * tell the page to suspend the socket at once.
   */
  void onBackground() {
    dictation.interrupt();
    if (backgrounded) return;
    backgrounded = true;
    dispatch(EVENT_BACKGROUND);
  }

  /** The active default network changed while the app is on screen. */
  void onNetworkChanged() {
    dispatch(EVENT_NETWORK);
  }

  /** This app's notification settings; the app's details page when the device has none. */
  private boolean openNotificationSettings() {
    Intent settings =
        new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
            .putExtra(Settings.EXTRA_APP_PACKAGE, activity.getPackageName());
    Intent details =
        new Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.parse("package:" + activity.getPackageName()));
    for (Intent intent : new Intent[] {settings, details}) {
      try {
        activity.startActivity(intent);
        return true;
      } catch (Exception ignored) {
        // Not available here: try the next one.
      }
    }
    return false;
  }

  void onDestroy() {
    updater.close();
    fileSave.onDestroy();
    dictation.close();
    imagePaste.close();
  }

  /** The WebView started loading a page (UI thread): the previous page's save handles end. */
  static void pageStarted() {
    EasyHubNativeHost host = current.get();
    if (host == null) return;
    Object previous = host.pageEpoch;
    host.pageEpoch = new Object();
    host.fileSave.release(previous);
    host.dictation.reset();
  }

  /**
   * Register once, before the first page load. Removing and re-adding a listener on a live page
   * invalidates every reply proxy of that frame, including Capacitor's bridge, and the next plugin
   * reply crashes the WebView natively. So the injection rule is every origin, and the allow-list
   * (bundled screen + saved relays, main frame) is enforced per message in onPostMessage;
   * navigation is limited by EasyHubWebViewClient.
   */
  void register(WebView webView) {
    if (webView == null) return;
    imagePaste.attach(webView);
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return;
    WebViewCompat.addWebMessageListener(webView, NAME, Collections.singleton("*"), this);
  }

  @Override
  public void onPostMessage(
      WebView view,
      WebMessageCompat message,
      Uri sourceOrigin,
      boolean isMainFrame,
      JavaScriptReplyProxy replyProxy) {
    String origin = OriginPolicy.originOf(sourceOrigin.toString());
    if (!isMainFrame || !OriginPolicy.isAllowed(origin, EasyHubOrigins.saved(activity))) return;
    try {
      JSONObject request = new JSONObject(message.getData());
      JSONObject args = request.optJSONObject("args");
      int id = request.getInt("id");
      String method = request.getString("method");
      JSONObject safeArgs = args == null ? new JSONObject() : args;
      if (EasyHubFileSave.handles(method)) {
        // Storage work runs off the UI thread; the reply arrives when it is done.
        fileSave.handle(
            method,
            safeArgs,
            pageEpoch,
            result -> activity.runOnUiThread(() -> reply(replyProxy, id, result)));
        return;
      }
      if (EasyHubDictation.handles(method)) {
        dictation.handle(
            method, safeArgs, result -> activity.runOnUiThread(() -> reply(replyProxy, id, result)));
        return;
      }
      reply(replyProxy, id, handle(method, safeArgs, OriginPolicy.isBundled(origin)));
    } catch (Exception ignored) {
      // Malformed message: no answer.
    }
  }

  private static void reply(JavaScriptReplyProxy replyProxy, int id, String result) {
    try {
      replyProxy.postMessage(
          new JSONObject()
              .put("id", id)
              .put("result", new JSONTokener(result).nextValue())
              .toString());
    } catch (Exception ignored) {
      // The page is gone.
    }
  }

  /** Tell the web app the token / permission / parked actions changed. */
  static void notifyWeb() {
    EasyHubNativeHost host = current.get();
    if (host != null) host.fireEvent();
  }

  private void fireEvent() {
    dispatch("easyhubnativepush");
  }

  /**
   * Fire a window event in the WebView (runs directly on the UI thread so background suspension
   * lands before the OS freezes the page).
   */
  private void dispatch(String event) {
    evaluate("window.dispatchEvent(new Event('" + event + "'))");
  }

  private void evaluate(String script) {
    WebView webView = activity.getBridge() == null ? null : activity.getBridge().getWebView();
    if (webView == null) return;
    if (Looper.myLooper() == Looper.getMainLooper()) webView.evaluateJavascript(script, null);
    else webView.post(() -> webView.evaluateJavascript(script, null));
  }

  private String permission() {
    boolean enabled = NotificationManagerCompat.from(activity).areNotificationsEnabled();
    boolean runtimeGranted =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU
            || ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS)
                == PackageManager.PERMISSION_GRANTED;
    if (enabled && runtimeGranted) return "granted";
    return EasyHubPushStore.permissionAsked(activity) ? "denied" : "prompt";
  }

  private void fetchToken() {
    if (FirebaseApp.getApps(activity).isEmpty()) return; // no google-services.json in this build
    FirebaseMessaging.getInstance()
        .getToken()
        .addOnSuccessListener(token -> {
          if (token != null && !token.equals(EasyHubPushStore.token(activity))) {
            EasyHubPushStore.setToken(activity, token);
          }
          fireEvent();
        });
  }

  private JSONObject state() throws Exception {
    String permission = permission();
    if ("granted".equals(permission) && EasyHubPushStore.token(activity).isEmpty()) fetchToken();
    return new JSONObject()
        .put("platform", "fcm")
        .put("token", EasyHubPushStore.token(activity))
        .put("publicKey", EasyHubKeys.publicKey(activity))
        .put("permission", permission);
  }

  void onPermissionResult() {
    fetchToken();
    fireEvent();
  }

  private String handle(String method, JSONObject args, boolean bundledPage) {
    try {
      switch (method) {
        case "setAllowedOrigins":
          // Only the bundled pairing screen may widen what can load.
          if (!bundledPage) return "false";
          JSONArray origins = args.optJSONArray("origins");
          List<String> list = new ArrayList<>();
          for (int i = 0; origins != null && i < origins.length(); i++)
            list.add(origins.optString(i));
          EasyHubOrigins.save(activity, OriginPolicy.sanitize(list));
          return "true";
        case "getNativeCapabilities":
          return "{\"fileSave\":1}";
        case "getPushState":
          return state().toString();
        case "requestPush":
          if (!"granted".equals(permission())) {
            EasyHubPushStore.setPermissionAsked(activity);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
              activity.runOnUiThread(() ->
                  ActivityCompat.requestPermissions(
                      activity,
                      new String[] {Manifest.permission.POST_NOTIFICATIONS},
                      PERMISSION_REQUEST));
            }
          }
          return state().toString();
        case "openNotificationSettings":
          return openNotificationSettings() ? "true" : "false";
        case "setNotificationLabels":
          return EasyHubPushStore.setLabels(
                  activity, args.optString("deny", ""), args.optString("allowOnce", ""))
              ? "true"
              : "false";
        case "peekPendingActions":
          return EasyHubPushStore.peekActions(activity, args.optString("hostId", "")).toString();
        case "ackPendingAction":
          EasyHubPushStore.ackAction(activity, args.optString("id", ""));
          return "true";
        case "getAppUpdate":
          return updater.get(args.optBoolean("check", false)).toString();
        case "startAppUpdate":
          return updater.start().toString();
        case "cancelAppUpdate":
          return updater.cancel().toString();
        case "installAppUpdate":
          return updater.install().toString();
        case "dismissAppUpdate":
          return updater.dismiss(args.optString("version", "")).toString();
        case "openAppUpdateInBrowser":
          return updater.openInBrowser() ? "true" : "false";
        case "openHostPicker":
          activity.openHostPicker();
          return "true";
        case "forgetHost": {
          // Only the bundled pairing screen may forget a saved PC or clear its origin storage.
          if (!bundledPage) return "false";
          String hostId = args.optString("hostId", "");
          String rawOrigin = args.optString("origin", "");
          boolean purgeOrigin = args.optBoolean("purgeOrigin", false);
          EasyHubPushStore.forgetHost(activity, hostId);
          EasyHubNotifications.cancelForHost(activity, hostId);
          purgeForgottenOrigin(rawOrigin, hostId, purgeOrigin);
          return "true";
        }
        case "clearForgottenHost": {
          // Only the bundled pairing screen may re-enable pushes for a re-paired PC.
          if (!bundledPage) return "false";
          EasyHubPushStore.clearForgottenHost(activity, args.optString("hostId", ""));
          return "true";
        }
        case "hasClipboardImage":
        case "hasClipboardMedia":
          return imagePaste.clipboardHasImage() ? "true" : "false";
        case "pasteClipboardImage":
        case "pasteClipboardMedia":
          return imagePaste.pasteClipboard() ? "true" : "false";
        default:
          return "null";
      }
    } catch (Exception e) {
      return "null";
    }
  }

  /**
   * Purges WebView localStorage/IndexedDB/Cache API and cookies for a forgotten relay origin when
   * no remaining saved PC shares it (or expires the device cookie matching `hostId` on a shared
   * origin). Never touches the bundled app origin.
   */
  private void purgeForgottenOrigin(String rawOrigin, String hostId, boolean purgeOrigin) {
    if (rawOrigin == null || rawOrigin.isEmpty()) return;
    List<String> sanitized = OriginPolicy.sanitize(Collections.singletonList(rawOrigin));
    if (sanitized.isEmpty()) return;
    String safeOrigin = sanitized.get(0);
    if (OriginPolicy.isBundled(safeOrigin)) return;
    activity.runOnUiThread(
        () -> {
          if (purgeOrigin) {
            try {
              WebStorage.getInstance().deleteOrigin(safeOrigin);
            } catch (Exception ignored) {
              // WebStorage may be unavailable before WebView initialization.
            }
          }
          try {
            CookieManager cookies = CookieManager.getInstance();
            String existing = cookies.getCookie(safeOrigin);
            if (existing != null && !existing.isEmpty()) {
              String secureAttr = safeOrigin.startsWith("https://") ? "; Secure" : "";
              for (String pair : existing.split(";")) {
                int eq = pair.indexOf('=');
                if (eq <= 0) continue;
                String name = pair.substring(0, eq).trim();
                String val = pair.substring(eq + 1).trim();
                if (name.isEmpty()) continue;
                if (purgeOrigin || ("easyhub_device".equals(name) && hostId.equals(val))) {
                  cookies.setCookie(
                      safeOrigin, name + "=; Max-Age=0; Path=/" + secureAttr + "; SameSite=Lax");
                }
              }
              cookies.flush();
            }
          } catch (Exception ignored) {
            // CookieManager unavailable in headless environments.
          }
        });
  }
}
