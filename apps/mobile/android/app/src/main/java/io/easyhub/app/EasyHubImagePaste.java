package io.easyhub.app;

import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.net.Uri;
import android.util.Base64;
import android.util.Pair;
import android.webkit.MimeTypeMap;
import android.webkit.WebView;
import androidx.core.view.ContentInfoCompat;
import androidx.core.view.ViewCompat;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import org.json.JSONObject;

/**
 * Images the user hands the page from outside it: the one a keyboard offers from the clipboard, a
 * drop, and the clipboard's image on the page's own request. Each reaches the page as a
 * `easyhubnativeimage` window event (shared/native-app.ts `NativeImageEvent`), which the composer
 * attaches like a chosen file. Text goes on to the WebView untouched.
 */
final class EasyHubImagePaste {
  static final String EVENT = "easyhubnativeimage";
  private static final String[] TYPES = {"image/*", "audio/*", "video/*"};

  /** Runs a script in the page (EasyHubNativeHost.evaluate). */
  interface Page {
    void evaluate(String script);
  }

  private final MainActivity activity;
  private final Page page;
  private final ExecutorService reader = Executors.newSingleThreadExecutor();

  EasyHubImagePaste(MainActivity activity, Page page) {
    this.activity = activity;
    this.page = page;
  }

  void attach(WebView webView) {
    ViewCompat.setOnReceiveContentListener(
        webView,
        TYPES,
        (view, payload) -> {
          Pair<ContentInfoCompat, ContentInfoCompat> split =
              payload.partition(item -> item.getUri() != null);
          if (split.first != null) deliver(split.first.getClip());
          return split.second;
        });
  }

  void close() {
    reader.shutdown();
  }

  /** Whether the clipboard holds a supported media item (image, audio, or video). */
  boolean clipboardHasImage() {
    ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
    ClipDescription description = clipboard == null ? null : clipboard.getPrimaryClipDescription();
    return description != null
        && (description.hasMimeType("image/*")
            || description.hasMimeType("audio/*")
            || description.hasMimeType("video/*"));
  }

  /** The clipboard's images go to the page; false when it holds none. */
  boolean pasteClipboard() {
    ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
    ClipData clip = clipboard == null ? null : clipboard.getPrimaryClip();
    return clip != null && deliver(clip);
  }

  private static boolean isSupportedMediaType(String type) {
    return type != null
        && (type.startsWith("image/") || type.startsWith("audio/") || type.startsWith("video/"));
  }

  /**
   * Each media item (image, audio, video) of `clip` is opened here, while the grant that came with
   * it holds, and read off the UI thread. False when none of its items opens.
   */
  private static final int MAX_CLIP_ITEMS = 8;

  private boolean deliver(ClipData clip) {
    ContentResolver resolver = activity.getContentResolver();
    boolean any = false;
    int count = Math.min(clip.getItemCount(), MAX_CLIP_ITEMS);
    for (int i = 0; i < count; i++) {
      Uri uri = clip.getItemAt(i).getUri();
      String type = uri == null ? null : resolver.getType(uri);
      if (!isSupportedMediaType(type)) continue;
      InputStream stream;
      try {
        stream = resolver.openInputStream(uri);
      } catch (Exception e) {
        continue;
      }
      if (stream == null) continue;
      any = true;
      reader.execute(() -> send(stream, type));
    }
    return any;
  }

  // WHY: Matches desktop/composer 12 MiB image cap and 25 MiB audio/video cap; rejects oversized clipboard media fail-closed before buffering/base64-encoding.
  private static final int MAX_IMAGE_BYTES = 12 * 1024 * 1024;
  private static final int MAX_MEDIA_BYTES = 25 * 1024 * 1024;

  private static String defaultNameForType(String type) {
    String extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(type);
    if (type.startsWith("audio/")) return "audio." + (extension == null ? "m4a" : extension);
    if (type.startsWith("video/")) return "video." + (extension == null ? "mp4" : extension);
    return "image." + (extension == null ? "png" : extension);
  }

  private void send(InputStream stream, String type) {
    int limit = type.startsWith("image/") ? MAX_IMAGE_BYTES : MAX_MEDIA_BYTES;
    try (InputStream in = stream) {
      ByteArrayOutputStream bytes = new ByteArrayOutputStream();
      byte[] block = new byte[64 * 1024];
      int total = 0;
      for (int read = in.read(block); read != -1; read = in.read(block)) {
        if (total + read > limit) return;
        bytes.write(block, 0, read);
        total += read;
      }
      JSONObject detail =
          new JSONObject()
              .put("name", defaultNameForType(type))
              .put("type", type)
              .put("data", Base64.encodeToString(bytes.toByteArray(), Base64.NO_WRAP));
      page.evaluate(
          "window.dispatchEvent(new CustomEvent('" + EVENT + "',{detail:" + detail + "}))");
    } catch (Exception ignored) {
      // The media could not be read: nothing is attached.
    }
  }
}
