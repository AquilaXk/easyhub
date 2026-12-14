package io.easyhub.app;

import android.app.PendingIntent;
import android.content.ActivityNotFoundException;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import androidx.core.content.ContextCompat;
import org.json.JSONObject;

/**
 * UI-thread share-sheet chooser and APK installer handoff for
 * {@link EasyHubFileSave}.
 */
final class FileSaveSharer {
  private static final long SHARE_SETTLE_MS = 700;

  /** A chooser on screen; resolved when the user comes back to the app. */
  private static final class Share {
    final EasyHubFileSave.Reply reply;
    BroadcastReceiver receiver;
    boolean chosen;

    Share(EasyHubFileSave.Reply reply) {
      this.reply = reply;
    }
  }

  private final MainActivity activity;
  private final Handler main = new Handler(Looper.getMainLooper());
  private Share pendingShare; // UI thread only

  FileSaveSharer(MainActivity activity) {
    this.activity = activity;
  }

  void onDestroy() {
    main.removeCallbacksAndMessages(null);
    resolveShare();
  }

  /** Back in the foreground: a chooser (if any) is gone — settle its result. */
  void onResume() {
    Share share = pendingShare;
    if (share == null) return;
    // The "chosen" broadcast can trail the activity resume slightly.
    main.postDelayed(
        () -> {
          if (pendingShare == share) resolveShare();
        },
        SHARE_SETTLE_MS);
  }

  void startShare(Uri uri, String mime, String name, EasyHubFileSave.Reply reply) {
    resolveShare(); // an older chooser is superseded
    if (FileSaveSessions.isApk(name, mime)) {
      startInstall(uri, reply);
      return;
    }
    Share share = new Share(reply);
    String action = activity.getPackageName() + ".FILE_SHARE_CHOSEN";
    share.receiver =
        new BroadcastReceiver() {
          @Override
          public void onReceive(Context context, Intent intent) {
            share.chosen = true;
          }
        };
    ContextCompat.registerReceiver(
        activity, share.receiver, new IntentFilter(action), ContextCompat.RECEIVER_NOT_EXPORTED);
    int flags =
        PendingIntent.FLAG_UPDATE_CURRENT
            | (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? PendingIntent.FLAG_MUTABLE : 0);
    PendingIntent chosen =
        PendingIntent.getBroadcast(activity, 0, new Intent(action).setPackage(activity.getPackageName()), flags);
    // The sheet previews the clip / EXTRA_TITLE; without them it shows the MediaStore id.
    Intent send =
        new Intent(Intent.ACTION_SEND)
            .setType(mime)
            .putExtra(Intent.EXTRA_STREAM, uri)
            .putExtra(Intent.EXTRA_TITLE, name)
            .putExtra(Intent.EXTRA_SUBJECT, name);
    send.setClipData(new ClipData(name, new String[] {mime}, new ClipData.Item(uri)));
    send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
    pendingShare = share;
    try {
      activity.startActivity(Intent.createChooser(send, name, chosen.getIntentSender()));
    } catch (ActivityNotFoundException | SecurityException e) {
      pendingShare = null;
      activity.unregisterReceiver(share.receiver);
      reply.send(EasyHubFileSave.error(e instanceof SecurityException ? "permission" : "invalid"));
    }
  }

  /** An APK goes straight to the package installer; opening it counts as handled. */
  private void startInstall(Uri uri, EasyHubFileSave.Reply reply) {
    Intent install =
        new Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, FileSaveSessions.APK_MIME)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
    try {
      activity.startActivity(install);
    } catch (ActivityNotFoundException | SecurityException e) {
      reply.send(EasyHubFileSave.error(e instanceof SecurityException ? "permission" : "invalid"));
      return;
    }
    sendShared(reply, true);
  }

  private void sendShared(EasyHubFileSave.Reply reply, boolean shared) {
    try {
      reply.send(EasyHubFileSave.ok(new JSONObject().put("shared", shared)));
    } catch (Exception ignored) {
      // The page is gone.
    }
  }

  /** Answer the pending chooser: dismissing it is a normal `shared: false`. */
  private void resolveShare() {
    Share share = pendingShare;
    if (share == null) return;
    pendingShare = null;
    try {
      activity.unregisterReceiver(share.receiver);
    } catch (IllegalArgumentException ignored) {
      // Already unregistered.
    }
    sendShared(share.reply, share.chosen);
  }
}
