package io.easyhub.app;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Release lookup, version comparison, and relay/GitHub scheduling policy for
 * {@link EasyHubAppUpdater}.
 */
final class AppUpdateReleaseLookup {
  static final String RELEASES_API = "https://api.github.com/repos/AquilaXk/easyhub/releases?per_page=20";
  static final String DOWNLOAD_PREFIX = "https://github.com/AquilaXk/easyhub/releases/download/";
  static final String TAG_PREFIX = "mobile-v";
  // A relay the build names (the relay_origin string resource, empty by default:
  // EasyHub has no default relay) tells the newest published version; GitHub's
  // 60/h anonymous limit is only touched when that is newer than the installed
  // app, or as a once-an-hour fallback if the relay is down or none is named.
  static final String RELAY_LATEST_PATH = "/app/latest.json";
  static final long CHECK_INTERVAL_MS = 10L * 60 * 1000;
  static final long GITHUB_FALLBACK_MS = 60L * 60 * 1000;
  static final int MAX_RESPONSE_BYTES = 4 * 1024 * 1024;

  static final int PLAN_UP_TO_DATE = 0;
  static final int PLAN_GITHUB = 1;
  static final int PLAN_SKIP = 2;

  private AppUpdateReleaseLookup() {}

  /** A published APK: what the release lookup found. */
  static final class Release {
    final String version;
    final String url;
    final long size; // 0 = not published
    final String digest; // lowercase sha256 hex, "" = not published

    Release(String version, String url, long size, String digest) {
      this.version = version;
      this.url = url;
      this.size = size;
      this.digest = digest;
    }

    JSONObject toJson() throws JSONException {
      return new JSONObject().put("version", version).put("url", url).put("size", size).put("digest", digest);
    }

    static Release fromJson(String json) {
      try {
        JSONObject o = new JSONObject(json);
        return new Release(o.getString("version"), o.getString("url"), o.optLong("size", 0), o.optString("digest", ""));
      } catch (JSONException e) {
        return null;
      }
    }
  }

  /** Delay until the next foreground check: the time left of the interval, a full interval when that makes no sense (clock moved). */
  static long nextCheckDelay(long lastCheck, long now) {
    long due = lastCheck + CHECK_INTERVAL_MS - now;
    return due > 0 && due < CHECK_INTERVAL_MS ? due : CHECK_INTERVAL_MS;
  }

  /**
   * What a lookup does. relayVersion is the version from a valid 200 relay
   * answer, or null when the relay is unavailable (unreachable, 404, any other
   * non-200, malformed body).
   *  - valid answer, not newer than installed -> PLAN_UP_TO_DATE (no GitHub call)
   *  - valid answer, newer                    -> PLAN_GITHUB
   *  - unavailable, last GitHub call >= 1 h ago (or clock went back) -> PLAN_GITHUB
   *  - unavailable, last GitHub call < 1 h ago -> PLAN_SKIP (counts as a failed check)
   */
  static int planLookup(String relayVersion, String installedVersion, long now, long lastGithubCheck) {
    if (relayVersion != null) {
      return compareVersions(relayVersion, installedVersion) > 0 ? PLAN_GITHUB : PLAN_UP_TO_DATE;
    }
    boolean recent = now >= lastGithubCheck && now - lastGithubCheck < GITHUB_FALLBACK_MS;
    return recent ? PLAN_SKIP : PLAN_GITHUB;
  }

  /** The relay's `app/latest.json` URL for a configured origin; empty when none is configured or it is not https. */
  static String relayLatestUrl(String origin) {
    String trimmed = origin == null ? "" : origin.trim();
    while (trimmed.endsWith("/")) trimmed = trimmed.substring(0, trimmed.length() - 1);
    return trimmed.startsWith("https://") && trimmed.length() > "https://".length() ? trimmed + RELAY_LATEST_PATH : "";
  }

  /** The version of a well-formed relay answer (version matches the strict APK url), else null. */
  static String parseRelayLatest(String json) {
    try {
      JSONObject o = new JSONObject(json);
      String version = o.optString("version", "");
      String url = o.optString("url", "");
      if (!version.matches("\\d+\\.\\d+\\.\\d+")) return null;
      if (!url.matches(
          Pattern.quote(DOWNLOAD_PREFIX + TAG_PREFIX + version + "/") + "[A-Za-z0-9_.-]+\\.apk")) {
        return null;
      }
      return version;
    } catch (JSONException e) {
      return null;
    }
  }

  /** The version from a valid 200 relay answer; throws on anything else (404 included) so the caller treats the relay as unavailable. */
  static String fetchRelayLatestVersion(String relayOrigin, String installedVersion) throws Exception {
    String latestUrl = relayLatestUrl(relayOrigin);
    if (latestUrl.isEmpty()) throw new IOException("no relay configured");
    HttpURLConnection connection = (HttpURLConnection) new URL(latestUrl).openConnection();
    try {
      connection.setInstanceFollowRedirects(false);
      connection.setConnectTimeout(10_000);
      connection.setReadTimeout(15_000);
      connection.setRequestProperty("Accept", "application/json");
      connection.setRequestProperty("User-Agent", "EasyHubApp/" + installedVersion);
      int code = connection.getResponseCode();
      if (code != 200) throw new IOException("HTTP " + code);
      String version = parseRelayLatest(readBody(connection));
      if (version == null) throw new IOException("bad relay answer");
      return version;
    } finally {
      connection.disconnect();
    }
  }

  static Release fetchGithubRelease(String installedVersion) throws Exception {
    HttpURLConnection connection = (HttpURLConnection) new URL(RELEASES_API).openConnection();
    try {
      connection.setConnectTimeout(10_000);
      connection.setReadTimeout(15_000);
      connection.setRequestProperty("Accept", "application/vnd.github+json");
      connection.setRequestProperty("User-Agent", "EasyHubApp/" + installedVersion);
      if (connection.getResponseCode() != 200) throw new IOException("HTTP " + connection.getResponseCode());
      return pick(new JSONArray(readBody(connection)), installedVersion);
    } finally {
      connection.disconnect();
    }
  }

  private static String readBody(HttpURLConnection connection) throws IOException {
    try (InputStream in = connection.getInputStream()) {
      ByteArrayOutputStream body = new ByteArrayOutputStream();
      byte[] buffer = new byte[16 * 1024];
      int n;
      while ((n = in.read(buffer)) > 0) {
        body.write(buffer, 0, n);
        if (body.size() > MAX_RESPONSE_BYTES) throw new IOException("response too large");
      }
      return new String(body.toByteArray(), StandardCharsets.UTF_8);
    }
  }

  /** Matches `\\d+(\\.\\d+)*` linearly with a length bound to avoid recursive regex backtracking. */
  static boolean isDottedVersion(String version) {
    if (version == null || version.isEmpty() || version.length() > 64) return false;
    boolean sawDigit = false;
    for (int i = 0; i < version.length(); i++) {
      char c = version.charAt(i);
      if (c >= '0' && c <= '9') {
        sawDigit = true;
      } else if (c == '.' && sawDigit) {
        sawDigit = false;
      } else {
        return false;
      }
    }
    return sawDigit;
  }

  /** The newest published `mobile-v*` release with a GitHub-hosted APK that is newer than the installed version. */
  static Release pick(JSONArray releases, String installedVersion) {
    Release best = null;
    for (int i = 0; i < releases.length(); i++) {
      JSONObject release = releases.optJSONObject(i);
      if (release == null || release.optBoolean("draft", false) || release.optBoolean("prerelease", false)) continue;
      String tag = release.optString("tag_name", "");
      if (!tag.startsWith(TAG_PREFIX)) continue;
      String version = tag.substring(TAG_PREFIX.length());
      if (!isDottedVersion(version)) continue;
      JSONObject apk = null;
      JSONArray assets = release.optJSONArray("assets");
      for (int j = 0; assets != null && j < assets.length() && apk == null; j++) {
        JSONObject asset = assets.optJSONObject(j);
        if (asset != null
            && asset.optString("name", "").endsWith(".apk")
            && asset.optString("browser_download_url", "").startsWith(DOWNLOAD_PREFIX)) {
          apk = asset;
        }
      }
      if (apk == null) continue;
      if (compareVersions(version, installedVersion) <= 0) continue;
      if (best != null && compareVersions(version, best.version) <= 0) continue;
      String digest = apk.optString("digest", "");
      best =
          new Release(
              version,
              apk.optString("browser_download_url"),
              Math.max(0, apk.optLong("size", 0)),
              digest.matches("(?i)sha256:[0-9a-f]{64}") ? digest.substring(7).toLowerCase() : "");
    }
    return best;
  }

  /** Numeric dotted compare; a non-numeric or missing part counts as 0. */
  static int compareVersions(String left, String right) {
    String[] a = left.split("\\.");
    String[] b = right.split("\\.");
    for (int i = 0; i < Math.max(a.length, b.length); i++) {
      long x = i < a.length ? leadingNumber(a[i]) : 0;
      long y = i < b.length ? leadingNumber(b[i]) : 0;
      if (x != y) return x < y ? -1 : 1;
    }
    return 0;
  }

  private static long leadingNumber(String part) {
    int end = 0;
    while (end < part.length() && end < 18 && part.charAt(end) >= '0' && part.charAt(end) <= '9') end++;
    return end == 0 ? 0 : Long.parseLong(part.substring(0, end));
  }
}
