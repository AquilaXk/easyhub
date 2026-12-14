package io.easyhub.app;

import android.content.ContentResolver;
import android.net.Uri;
import android.util.Base64;
import androidx.core.content.FileProvider;
import io.easyhub.app.FileSaveStorage.Sink;
import java.io.IOException;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.atomic.AtomicBoolean;
import org.json.JSONObject;

/**
 * Native save sink for files the phone page downloaded (the Android half of
 * shared/native-file-save.ts; rules and error codes live in FileSaveSessions,
 * platform storage in {@link FileSaveStorage}, and share/install UI in
 * {@link FileSaveSharer}).
 *
 * All storage work runs on one background thread (never the UI thread), so
 * writes stay ordered; chunks are flushed per write and fsync'd once in
 * finish() before publish (matching iOS EasyHubFileSave.swift).
 * Validation failures (bad offset, overflow, bad base64) leave the handle
 * open for the page to abort; storage / I/O failures delete the partial file
 * and invalidate the handle. Handles belong to the page that began them:
 * navigating the WebView (or destroying the activity) aborts them.
 */
final class EasyHubFileSave {
  interface Reply {
    void send(String resultJson);
  }

  private static final AtomicBoolean STARTUP_CLEANED = new AtomicBoolean(false);

  static boolean handles(String method) {
    switch (method) {
      case "fileSaveBegin":
      case "fileSaveWrite":
      case "fileSaveFinish":
      case "fileSaveAbort":
      case "fileSaveShare":
        return true;
      default:
        return false;
    }
  }

  private final MainActivity activity;
  private final FileSaveSessions sessions = new FileSaveSessions();
  private final FileSaveSharer sharer;
  private final ExecutorService executor =
      Executors.newSingleThreadExecutor(
          runnable -> {
            Thread thread = new Thread(runnable, "easyhub-file-save");
            thread.setDaemon(true);
            return thread;
          });

  EasyHubFileSave(MainActivity activity) {
    this.activity = activity;
    this.sharer = new FileSaveSharer(activity);
    // Once per process: every earlier session died with it, so any pending
    // entry still owned by the app is stale.
    if (STARTUP_CLEANED.compareAndSet(false, true)) submit(() -> FileSaveStorage.cleanStale(activity), null);
  }

  /** The page that owns `owner` went away: drop its sessions and partial files. */
  void release(Object owner) {
    submit(() -> discardAll(sessions.take(owner)), null);
  }

  void onDestroy() {
    sharer.onDestroy();
    submit(() -> discardAll(sessions.take(null)), null);
    executor.shutdown();
  }

  /** Back in the foreground: a chooser (if any) is gone — settle its result. */
  void onResume() {
    sharer.onResume();
  }

  /** `reply` receives the JSON result; the call never throws. */
  void handle(String method, JSONObject args, Object owner, Reply reply) {
    submit(
        () -> {
          switch (method) {
            case "fileSaveBegin":
              reply.send(begin(args, owner));
              break;
            case "fileSaveWrite":
              reply.send(write(args, owner));
              break;
            case "fileSaveFinish":
              reply.send(finish(args, owner));
              break;
            case "fileSaveAbort":
              reply.send(abort(args, owner));
              break;
            default:
              share(args, owner, reply);
          }
        },
        reply);
  }

  private void submit(Runnable work, Reply reply) {
    try {
      executor.execute(
          () -> {
            try {
              work.run();
            } catch (RuntimeException e) {
              if (reply != null) reply.send(error("storage"));
            }
          });
    } catch (RejectedExecutionException e) {
      if (reply != null) reply.send(error("unknown-handle"));
    }
  }

  static String error(String code) {
    try {
      return new JSONObject().put("ok", false).put("error", code).toString();
    } catch (Exception e) {
      return "null";
    }
  }

  static String ok(JSONObject body) {
    try {
      return body.put("ok", true).toString();
    } catch (Exception e) {
      return "null";
    }
  }

  private ContentResolver resolver() {
    return activity.getContentResolver();
  }

  // ---- begin / write / finish / abort / share ------------------------------

  private String begin(JSONObject args, Object owner) {
    Long size = FileSaveSessions.exactLong(args.opt("size"));
    String bad = FileSaveSessions.checkBegin(size);
    if (bad != null) return error(bad);
    FileSaveSessions.Session session = sessions.open(owner, size);
    if (session == null) return error("storage");
    Sink sink = new Sink();
    sink.name = FileSaveSessions.sanitizeName(args.optString("name", ""));
    sink.mime = FileSaveSessions.sanitizeMime(args.optString("mime", ""));
    try {
      FileSaveStorage.open(activity, sink, size);
    } catch (SecurityException e) {
      sink.discard(resolver());
      sessions.remove(session);
      return error("permission");
    } catch (IOException | RuntimeException e) {
      sink.discard(resolver());
      sessions.remove(session);
      return error("storage");
    }
    session.target = sink;
    try {
      return ok(new JSONObject().put("handle", session.handle));
    } catch (Exception e) {
      return error("storage");
    }
  }

  private String write(JSONObject args, Object owner) {
    FileSaveSessions.Session session = sessions.find(args.optString("handle", null), owner);
    if (session == null || !(session.target instanceof Sink)) return error("unknown-handle");
    Sink sink = (Sink) session.target;
    String data = args.optString("data", "");
    if (data.isEmpty() || data.length() > FileSaveSessions.MAX_BASE64_CHARS) return error("invalid");
    byte[] bytes;
    try {
      bytes = Base64.decode(data, Base64.DEFAULT);
    } catch (IllegalArgumentException e) {
      return error("invalid");
    }
    String bad = FileSaveSessions.checkWrite(session, FileSaveSessions.exactLong(args.opt("offset")), bytes.length);
    if (bad != null) return error(bad);
    try {
      sink.out.write(bytes);
      sink.out.flush();
    } catch (IOException | RuntimeException e) {
      sink.discard(resolver());
      sessions.remove(session);
      return error("storage");
    }
    session.written += bytes.length;
    try {
      return ok(new JSONObject().put("handle", session.handle).put("written", session.written));
    } catch (Exception e) {
      return error("storage");
    }
  }

  private String finish(JSONObject args, Object owner) {
    FileSaveSessions.Session session = sessions.find(args.optString("handle", null), owner);
    if (session == null || !(session.target instanceof Sink)) return error("unknown-handle");
    String bad = FileSaveSessions.checkFinish(session, FileSaveSessions.exactLong(args.opt("size")));
    if (bad != null) return error(bad);
    Sink sink = (Sink) session.target;
    try {
      sink.out.flush();
      sink.out.getFD().sync();
      sink.closeQuietly();
      String displayName = FileSaveStorage.publish(activity, sink);
      sink.name = displayName; // the name actually published; titles the share sheet
      sessions.markFinished(session);
      return ok(
          new JSONObject()
              .put("handle", session.handle)
              .put("displayName", displayName)
              .put("size", session.size)
              // API 29+: published MediaStore Downloads entry; below: app-private, reachable only via share.
              .put("persisted", FileSaveStorage.usesMediaStore()));
    } catch (SecurityException e) {
      sink.discard(resolver());
      sessions.remove(session);
      return error("permission");
    } catch (Exception e) {
      sink.discard(resolver());
      sessions.remove(session);
      return error("storage");
    }
  }

  private String abort(JSONObject args, Object owner) {
    String handle = args.optString("handle", null);
    FileSaveSessions.Session session = sessions.find(handle, owner);
    // A finished file is already published: abort has nothing to undo.
    if (session == null || session.finished || !(session.target instanceof Sink)) return error("unknown-handle");
    ((Sink) session.target).discard(resolver());
    sessions.remove(session);
    try {
      return ok(new JSONObject().put("handle", session.handle));
    } catch (Exception e) {
      return error("storage");
    }
  }

  private void discardAll(List<FileSaveSessions.Session> taken) {
    for (FileSaveSessions.Session session : taken) {
      // Finished files stay (they are published); only partial ones go.
      if (!session.finished && session.target instanceof Sink) ((Sink) session.target).discard(resolver());
    }
  }

  private void share(JSONObject args, Object owner, Reply reply) {
    FileSaveSessions.Session session = sessions.find(args.optString("handle", null), owner);
    if (session == null || !session.finished || !(session.target instanceof Sink)) {
      reply.send(error("unknown-handle"));
      return;
    }
    Sink sink = (Sink) session.target;
    Uri uri;
    try {
      uri =
          sink.uri != null
              ? sink.uri
              : FileProvider.getUriForFile(activity, activity.getPackageName() + ".fileprovider", sink.file);
    } catch (RuntimeException e) {
      reply.send(error("storage"));
      return;
    }
    String mime = sink.mime;
    String name = sink.name;
    activity.runOnUiThread(() -> sharer.startShare(uri, mime, name, reply));
  }
}
