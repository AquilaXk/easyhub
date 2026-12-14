package io.easyhub.app;

import android.app.DownloadManager;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import androidx.core.content.FileProvider;
import io.easyhub.app.AppUpdateReleaseLookup.Release;
import java.io.File;
import java.io.IOException;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Android self-update behind the native bridge: the APK is a GitHub Release
 * asset on `mobile-v*` tags. Release lookup and version selection live in
 * {@link AppUpdateReleaseLookup}; APK verification and cleanup live in
 * {@link AppUpdateVerifier}. This class owns the persisted state machine,
 * DownloadManager lifecycle, and package-installer handoff. Every change calls
 * `onChange` (the web app listens for `easyhubnativeupdate`).
 *
 * Statuses: idle, checking, up-to-date, available, downloading, ready,
 * needs-permission, installing, failed (+ error network|verify|storage|install).
 */
final class EasyHubAppUpdater {
  private static final String PREFS_NAME = "easyhub_app_update";
  private static final String PREF_LAST_CHECK = "last_check";
  private static final String PREF_AVAILABLE = "available";
  private static final String PREF_TARGET = "target";
  private static final String PREF_DOWNLOAD_ID = "download_id";
  private static final String PREF_DISMISSED = "dismissed_version";
  private static final String PREF_AUTO = "auto_download";
  private static final String PREF_AUTO_BLOCKED = "auto_blocked_version";
  private static final String PREF_GITHUB_CHECK = "github_check";
  // Progress reaches the web app at most ~4 times a second.
  private static final long POLL_MS = 250;

  // One release lookup per process, whichever updater instance (activity
  // recreation) asked; its result goes to the newest instance.
  private static final AtomicBoolean LOOKUP_RUNNING = new AtomicBoolean(false);
  private static final AtomicReference<EasyHubAppUpdater> ACTIVE = new AtomicReference<>(null);

  private static final ScheduledExecutorService WORK =
      Executors.newSingleThreadScheduledExecutor(
          runnable -> {
            Thread thread = new Thread(runnable, "easyhub-app-update");
            thread.setDaemon(true);
            return thread;
          });

  private final MainActivity activity;
  private final Context context;
  private final Runnable onChange;
  private final String installed;

  private String status = "idle";
  private String error = null;
  private Release available = null; // newest release found by the last lookup
  private Release target = null; // the release being downloaded / ready
  private long downloadId = -1;
  private long received = 0;
  private long total = 0;
  // Bumped whenever a download is (re)scheduled or dropped: a poll or
  // verification carries the number it started with and exits when it is stale.
  private long pollGeneration = 0;
  private boolean installerLaunched = false;
  private boolean closed = false;
  private boolean foreground = false;
  private boolean auto = false; // the current download was started automatically
  private final Handler handler = new Handler(Looper.getMainLooper());
  private final Runnable tickTask = this::tick;
  // The last finished lookup: when, and "network" if it failed (cleared by a success).
  private String lastCheckError = null;
  private long lastCheckAt = 0;

  EasyHubAppUpdater(MainActivity activity, Runnable onChange) {
    this.activity = activity;
    this.context = activity.getApplicationContext();
    this.onChange = onChange;
    this.installed = installedVersionName();
    SharedPreferences prefs = prefs();
    available = Release.fromJson(prefs.getString(PREF_AVAILABLE, ""));
    if (available != null && AppUpdateReleaseLookup.compareVersions(available.version, installed) <= 0) {
      available = null;
      prefs.edit().remove(PREF_AVAILABLE).apply();
    }
    target = Release.fromJson(prefs.getString(PREF_TARGET, ""));
    downloadId = prefs.getLong(PREF_DOWNLOAD_ID, -1);
    // The update was installed (or a newer build sideloaded): nothing to resume.
    if (target != null && (downloadId < 0 || AppUpdateReleaseLookup.compareVersions(target.version, installed) <= 0)) {
      dropDownload();
    }
    if (target != null) {
      auto = prefs.getBoolean(PREF_AUTO, false);
      status = "downloading";
      total = target.size;
    } else if (available != null) {
      status = "available";
    } else if (prefs.getLong(PREF_LAST_CHECK, 0) > 0) {
      status = "up-to-date";
    }
    ACTIVE.set(this);
    WORK.execute(this::startupCleanup);
  }

  /** Under the lock, so the retained target is whatever is current now and a
   *  `start()` in between is never wiped. */
  private synchronized void startupCleanup() {
    if (closed) return;
    AppUpdateVerifier.cleanup(context, target == null ? null : target.version);
    schedulePoll();
  }

  void close() {
    synchronized (this) {
      closed = true;
      foreground = false;
      handler.removeCallbacks(tickTask);
    }
  }

  // ---- bridge calls ----

  synchronized JSONObject get(boolean check) throws JSONException {
    boolean idle =
        "idle".equals(status)
            || "up-to-date".equals(status)
            || "available".equals(status)
            || "failed".equals(status)
            || "checking".equals(status);
    long now = System.currentTimeMillis();
    long last = prefs().getLong(PREF_LAST_CHECK, 0);
    if (idle && (check || now < last || now - last >= AppUpdateReleaseLookup.CHECK_INTERVAL_MS)) beginLookup(check);
    return state();
  }

  synchronized JSONObject start() throws JSONException {
    if (available == null || !("available".equals(status) || "failed".equals(status))) return state();
    startDownload(false);
    return state();
  }

  /** Enqueue the download of `available` (the verified path is the same for a tap and for an automatic start). */
  private void startDownload(boolean automatic) throws JSONException {
    File dir = AppUpdateVerifier.updatesDir(context);
    if (dir == null) {
      fail("storage");
      return;
    }
    dropDownload();
    try {
      DownloadManager.Request request =
          new DownloadManager.Request(Uri.parse(available.url))
              .setTitle("EasyHub " + available.version)
              .setMimeType(FileSaveSessions.APK_MIME)
              .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE)
              .setDestinationInExternalFilesDir(
                  context, null, AppUpdateVerifier.UPDATES_DIR + "/" + AppUpdateVerifier.fileName(available.version));
      downloadId = downloads().enqueue(request);
    } catch (RuntimeException e) {
      fail("storage");
      return;
    }
    target = available;
    auto = automatic;
    received = 0;
    total = target.size;
    prefs()
        .edit()
        .putString(PREF_TARGET, target.toJson().toString())
        .putLong(PREF_DOWNLOAD_ID, downloadId)
        .putBoolean(PREF_AUTO, automatic)
        .apply();
    status = "downloading";
    error = null;
    changed();
    schedulePoll();
  }

  /** Never auto-download this version again (explicit cancel, or its auto-download failed verification). */
  private void blockAuto(String version) {
    prefs().edit().putString(PREF_AUTO_BLOCKED, version).apply();
  }

  synchronized JSONObject cancel() throws JSONException {
    if ("installing".equals(status)) return state();
    boolean busy =
        "downloading".equals(status)
            || "ready".equals(status)
            || "needs-permission".equals(status)
            || "failed".equals(status);
    if (busy) {
      Release shown = target != null ? target : available;
      if (shown != null) blockAuto(shown.version);
    }
    dropDownload();
    if (busy) {
      status = available != null ? "available" : "idle";
      error = null;
      changed();
    }
    return state();
  }

  synchronized JSONObject install() throws JSONException {
    if (!"ready".equals(status) && !"needs-permission".equals(status)) return state();
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !context.getPackageManager().canRequestPackageInstalls()) {
      status = "needs-permission";
      error = null;
      changed();
      Intent settings =
          new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + context.getPackageName()));
      activity.runOnUiThread(
          () -> {
            try {
              activity.startActivity(settings);
            } catch (ActivityNotFoundException e) {
              synchronized (this) {
                if ("needs-permission".equals(status)) fail("install");
              }
            }
          });
      return state();
    }
    status = "installing";
    error = null;
    installerLaunched = false;
    changed();
    final Release release = target;
    WORK.execute(() -> installNow(release));
    return state();
  }

  synchronized JSONObject dismiss(String version) throws JSONException {
    if (!version.isEmpty()) {
      prefs().edit().putString(PREF_DISMISSED, version).apply();
      changed();
    }
    return state();
  }

  synchronized boolean openInBrowser() {
    Release release = target != null ? target : available;
    if (release == null) return false;
    try {
      activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(release.url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
      return true;
    } catch (ActivityNotFoundException e) {
      return false;
    }
  }

  /** Foreground timer (main thread): the throttled `get(false)` check, then again when it is due. */
  private synchronized void tick() {
    if (closed || !foreground) return;
    try {
      get(false);
    } catch (JSONException e) {
      // state() only fails on a JSON key problem; nothing to report.
    }
    handler.postDelayed(
        tickTask, AppUpdateReleaseLookup.nextCheckDelay(prefs().getLong(PREF_LAST_CHECK, 0), System.currentTimeMillis()));
  }

  /** The activity left the foreground: stop the timer. */
  synchronized void onPause() {
    foreground = false;
    handler.removeCallbacks(tickTask);
  }

  /** Back from the unknown-sources settings or from the system installer; also the foreground check. */
  synchronized void onResume() {
    foreground = true;
    handler.removeCallbacks(tickTask);
    tick();
    if ("needs-permission".equals(status)) {
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O || context.getPackageManager().canRequestPackageInstalls()) {
        status = "ready";
      }
      changed();
    } else if ("installing".equals(status) && installerLaunched) {
      // The installer closed without replacing the app (cancelled or failed).
      installerLaunched = false;
      status = "ready";
      changed();
    }
  }

  // ---- state ----

  private synchronized JSONObject state() throws JSONException {
    JSONObject json = new JSONObject().put("status", status).put("installed", installed);
    Release shown = target != null ? target : available;
    if (shown != null) {
      json.put("version", shown.version);
      if (shown.version.equals(prefs().getString(PREF_DISMISSED, ""))) json.put("dismissed", true);
    }
    if (target != null) {
      if (auto) json.put("auto", true);
      json.put("receivedBytes", received);
      long totalBytes = total > 0 ? total : target.size;
      if (totalBytes > 0) json.put("totalBytes", totalBytes);
    }
    if ("failed".equals(status) && error != null) json.put("error", error);
    if (lastCheckError != null) json.put("lastCheckError", lastCheckError).put("lastCheckAt", lastCheckAt);
    return json;
  }

  private void changed() {
    if (!closed) onChange.run();
  }

  private void fail(String reason) {
    status = "failed";
    error = reason;
    changed();
  }

  private SharedPreferences prefs() {
    return context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
  }

  private DownloadManager downloads() {
    return (DownloadManager) context.getSystemService(Context.DOWNLOAD_SERVICE);
  }

  private String installedVersionName() {
    try {
      String name = context.getPackageManager().getPackageInfo(context.getPackageName(), 0).versionName;
      return name == null ? "" : name;
    } catch (PackageManager.NameNotFoundException e) {
      return "";
    }
  }

  // ---- release lookup ----

  private void beginLookup(boolean manual) {
    if (manual && !"checking".equals(status)) {
      status = "checking";
      error = null;
      changed();
    }
    if (!LOOKUP_RUNNING.compareAndSet(false, true)) return;
    // The attempt counts from now: a restart mid-lookup must not fire another.
    prefs().edit().putLong(PREF_LAST_CHECK, System.currentTimeMillis()).commit();
    WORK.execute(
        () -> {
          Release found = null;
          boolean ok = true;
          try {
            found = lookup();
          } catch (Exception e) {
            ok = false;
          }
          LOOKUP_RUNNING.set(false);
          EasyHubAppUpdater latest = ACTIVE.get();
          if (latest != null) latest.finishLookup(found, ok);
        });
  }

  private synchronized void finishLookup(Release found, boolean ok) {
    if (closed) return;
    if (target != null || "ready".equals(status) || "installing".equals(status) || "needs-permission".equals(status)) {
      return; // a download took over meanwhile
    }
    if (!ok) {
      // A background lookup that fails keeps the status (a manual one reports
      // it) but is recorded for `state()`.
      lastCheckError = "network";
      lastCheckAt = System.currentTimeMillis();
      if ("checking".equals(status)) fail("network");
      else changed();
      return;
    }
    boolean hadError = lastCheckError != null;
    lastCheckError = null;
    lastCheckAt = System.currentTimeMillis();
    boolean same = found == null ? available == null : available != null && available.version.equals(found.version);
    available = found;
    if (found == null) prefs().edit().remove(PREF_AVAILABLE).apply();
    else {
      try {
        prefs().edit().putString(PREF_AVAILABLE, found.toJson().toString()).apply();
      } catch (JSONException e) {
        // Not persisted: the next lookup finds it again.
      }
    }
    String next = found == null ? "up-to-date" : "available";
    if (!same || !next.equals(status)) {
      status = next;
      error = null;
      changed();
    } else if (hadError) {
      changed();
    }
    // Download by itself; the user still taps Install. `dismissed` only hides the toast.
    if (found != null && "available".equals(status) && !found.version.equals(prefs().getString(PREF_AUTO_BLOCKED, ""))) {
      try {
        startDownload(true);
      } catch (JSONException e) {
        // Not started: the next lookup tries again.
      }
    }
  }

  /**
   * The relay is asked every interval (it is not rate limited); GitHub only when
   * the relay reports a newer version, or, with the relay unreachable, at most
   * once per GITHUB_FALLBACK_MS. The relay answer is only a hint: the release
   * itself still comes from the GitHub lookup and is verified as before.
   */
  private Release lookup() throws Exception {
    String relayVersion = null; // null = relay unavailable
    try {
      relayVersion = AppUpdateReleaseLookup.fetchRelayLatestVersion(context.getString(R.string.relay_origin), installed);
    } catch (Exception e) {
      // Unreachable, 404 (old relay or no release known), any non-200 or a bad body.
    }
    switch (AppUpdateReleaseLookup.planLookup(
        relayVersion, installed, System.currentTimeMillis(), prefs().getLong(PREF_GITHUB_CHECK, 0))) {
      case AppUpdateReleaseLookup.PLAN_GITHUB:
        prefs().edit().putLong(PREF_GITHUB_CHECK, System.currentTimeMillis()).commit();
        return AppUpdateReleaseLookup.fetchGithubRelease(installed);
      case AppUpdateReleaseLookup.PLAN_UP_TO_DATE:
        return null;
      default:
        throw new IOException("relay unavailable, GitHub fallback not due");
    }
  }

  // ---- download + install ----

  /** Forget the download (and its file); lookup results stay. */
  private void dropDownload() {
    if (downloadId >= 0) {
      try {
        downloads().remove(downloadId);
      } catch (RuntimeException e) {
        // Already gone.
      }
    }
    downloadId = -1;
    target = null;
    auto = false;
    pollGeneration++;
    received = 0;
    total = 0;
    prefs().edit().remove(PREF_TARGET).remove(PREF_DOWNLOAD_ID).remove(PREF_AUTO).apply();
    AppUpdateVerifier.cleanup(context, null);
  }

  /** Start polling the current download; any earlier poll becomes stale. */
  private synchronized void schedulePoll() {
    if (closed || !"downloading".equals(status)) return;
    final long generation = ++pollGeneration;
    WORK.execute(() -> poll(generation));
  }

  /** One DownloadManager query; reschedules itself while the download runs. */
  private void poll(long generation) {
    long id;
    synchronized (this) {
      if (closed || generation != pollGeneration || !"downloading".equals(status)) return;
      id = downloadId;
    }
    int downloadStatus = -1; // -1: the entry no longer exists
    int reason = 0;
    long got = 0;
    long all = -1;
    Cursor cursor = downloads().query(new DownloadManager.Query().setFilterById(id));
    try {
      if (cursor != null && cursor.moveToFirst()) {
        downloadStatus = cursor.getInt(cursor.getColumnIndexOrThrow(DownloadManager.COLUMN_STATUS));
        reason = cursor.getInt(cursor.getColumnIndexOrThrow(DownloadManager.COLUMN_REASON));
        got = cursor.getLong(cursor.getColumnIndexOrThrow(DownloadManager.COLUMN_BYTES_DOWNLOADED_SO_FAR));
        all = cursor.getLong(cursor.getColumnIndexOrThrow(DownloadManager.COLUMN_TOTAL_SIZE_BYTES));
      }
    } finally {
      if (cursor != null) cursor.close();
    }
    synchronized (this) {
      if (closed || generation != pollGeneration || !"downloading".equals(status)) return;
      if (downloadStatus == -1) {
        // Removed outside the app (system Downloads UI).
        dropDownload();
        status = available != null ? "available" : "idle";
        changed();
        return;
      }
      if (downloadStatus == DownloadManager.STATUS_FAILED) {
        dropDownload();
        fail(
            reason == DownloadManager.ERROR_INSUFFICIENT_SPACE
                    || reason == DownloadManager.ERROR_DEVICE_NOT_FOUND
                    || reason == DownloadManager.ERROR_FILE_ERROR
                ? "storage"
                : "network");
        return;
      }
      if (all > 0) total = all;
      if (downloadStatus == DownloadManager.STATUS_SUCCESSFUL) {
        got = total > 0 ? total : got;
      }
      if (got != received) {
        received = got;
        changed();
      }
      if (downloadStatus != DownloadManager.STATUS_SUCCESSFUL) {
        WORK.schedule(() -> poll(generation), POLL_MS, TimeUnit.MILLISECONDS);
        return;
      }
    }
    verifyDownloaded(generation);
  }

  private void verifyDownloaded(long generation) {
    Release release;
    synchronized (this) {
      if (closed || generation != pollGeneration) return;
      release = target;
    }
    File dir = AppUpdateVerifier.updatesDir(context);
    boolean ok =
        release != null
            && dir != null
            && AppUpdateVerifier.verify(context, release, new File(dir, AppUpdateVerifier.fileName(release.version)));
    synchronized (this) {
      if (closed || generation != pollGeneration || !"downloading".equals(status)) return;
      if (ok) {
        status = "ready";
        error = null;
      } else {
        if (auto && release != null) blockAuto(release.version);
        dropDownload();
        status = "failed";
        error = "verify";
      }
      changed();
    }
  }

  private void installNow(Release release) {
    File dir = AppUpdateVerifier.updatesDir(context);
    File file = release == null || dir == null ? null : new File(dir, AppUpdateVerifier.fileName(release.version));
    // Checked again right before install: the file sits in storage other apps
    // may write to on older releases.
    boolean ok = file != null && AppUpdateVerifier.verify(context, release, file);
    synchronized (this) {
      if (closed || !"installing".equals(status)) return;
      if (!ok) {
        if (auto && release != null) blockAuto(release.version);
        dropDownload();
        status = "failed";
        error = "verify";
        changed();
        return;
      }
    }
    Intent intent;
    try {
      Uri uri = FileProvider.getUriForFile(context, context.getPackageName() + ".fileprovider", file);
      intent =
          new Intent(Intent.ACTION_VIEW)
              .setDataAndType(uri, FileSaveSessions.APK_MIME)
              .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
    } catch (IllegalArgumentException e) {
      synchronized (this) {
        if ("installing".equals(status)) fail("install");
      }
      return;
    }
    final Intent launch = intent;
    activity.runOnUiThread(
        () -> {
          synchronized (this) {
            if (!"installing".equals(status)) return;
            try {
              activity.startActivity(launch);
              installerLaunched = true;
            } catch (RuntimeException e) {
              fail("install");
            }
          }
        });
  }

  // Package-private forwarding helpers for tests referencing EasyHubAppUpdater directly.
  static long nextCheckDelay(long lastCheck, long now) {
    return AppUpdateReleaseLookup.nextCheckDelay(lastCheck, now);
  }

  static int planLookup(String relayVersion, String installedVersion, long now, long lastGithubCheck) {
    return AppUpdateReleaseLookup.planLookup(relayVersion, installedVersion, now, lastGithubCheck);
  }

  static String relayLatestUrl(String origin) {
    return AppUpdateReleaseLookup.relayLatestUrl(origin);
  }

  static String parseRelayLatest(String json) {
    return AppUpdateReleaseLookup.parseRelayLatest(json);
  }

  static boolean isDottedVersion(String version) {
    return AppUpdateReleaseLookup.isDottedVersion(version);
  }

  static Release pick(JSONArray releases, String installedVersion) {
    return AppUpdateReleaseLookup.pick(releases, installedVersion);
  }

  static int compareVersions(String left, String right) {
    return AppUpdateReleaseLookup.compareVersions(left, right);
  }
}
