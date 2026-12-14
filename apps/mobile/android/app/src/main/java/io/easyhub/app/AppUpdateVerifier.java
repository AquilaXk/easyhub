package io.easyhub.app;

import android.content.Context;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.os.Build;
import androidx.core.content.pm.PackageInfoCompat;
import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;

/**
 * APK storage management and cryptographic/package verification for
 * {@link EasyHubAppUpdater}.
 */
final class AppUpdateVerifier {
  static final String UPDATES_DIR = "updates";
  private static final char[] HEX_DIGITS = "0123456789abcdef".toCharArray();

  private AppUpdateVerifier() {}

  static String fileName(String version) {
    return "easyhub-" + version + ".apk";
  }

  static File updatesDir(Context context) {
    File base = context.getExternalFilesDir(null);
    if (base == null) return null;
    File dir = new File(base, UPDATES_DIR);
    return dir.isDirectory() || dir.mkdirs() ? dir : null;
  }

  /** Delete every APK in `updates/` except the one for `keepVersion`. */
  static void cleanup(Context context, String keepVersion) {
    File dir = updatesDir(context);
    File[] files = dir == null ? null : dir.listFiles();
    if (files == null) return;
    for (File file : files) {
      if ((keepVersion == null || !file.getName().equals(fileName(keepVersion))) && !file.delete()) {
        file.deleteOnExit();
      }
    }
  }

  @SuppressWarnings("deprecation")
  static boolean verify(Context context, AppUpdateReleaseLookup.Release release, File file) {
    try {
      if (!file.isFile()) return false;
      if (release.size > 0 && file.length() != release.size) return false;
      if (!release.digest.isEmpty() && !release.digest.equals(sha256(file))) return false;
      PackageManager packages = context.getPackageManager();
      int flags =
          Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
              ? PackageManager.GET_SIGNING_CERTIFICATES
              : PackageManager.GET_SIGNATURES;
      PackageInfo archive = packages.getPackageArchiveInfo(file.getAbsolutePath(), flags);
      if (archive == null || !context.getPackageName().equals(archive.packageName)) return false;
      PackageInfo current = packages.getPackageInfo(context.getPackageName(), flags);
      if (PackageInfoCompat.getLongVersionCode(archive) <= PackageInfoCompat.getLongVersionCode(current)) {
        return false;
      }
      Set<Signature> signers = signers(archive);
      return !signers.isEmpty() && signers.equals(signers(current));
    } catch (Exception e) {
      return false;
    }
  }

  @SuppressWarnings("deprecation")
  private static Set<Signature> signers(PackageInfo info) {
    Signature[] list = null;
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
      SigningInfo signing = info.signingInfo;
      if (signing != null) list = signing.getApkContentsSigners();
    } else {
      list = info.signatures;
    }
    return list == null ? new HashSet<>() : new HashSet<>(Arrays.asList(list));
  }

  private static String sha256(File file) throws Exception {
    MessageDigest digest = MessageDigest.getInstance("SHA-256");
    try (InputStream in = new FileInputStream(file)) {
      byte[] buffer = new byte[64 * 1024];
      int n;
      while ((n = in.read(buffer)) > 0) digest.update(buffer, 0, n);
    }
    byte[] hash = digest.digest();
    char[] hex = new char[hash.length * 2];
    for (int i = 0; i < hash.length; i++) {
      int v = hash[i] & 0xff;
      hex[i * 2] = HEX_DIGITS[v >>> 4];
      hex[i * 2 + 1] = HEX_DIGITS[v & 0x0f];
    }
    return new String(hex);
  }
}
