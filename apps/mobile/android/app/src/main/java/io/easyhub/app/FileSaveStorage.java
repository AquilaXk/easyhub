package io.easyhub.app;

import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.ParcelFileDescriptor;
import android.provider.MediaStore;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;

/**
 * Platform file storage backend for {@link EasyHubFileSave}: MediaStore
 * Downloads on Android 10+ (API 29+) and app-specific external Downloads
 * `.part` files below API 29.
 */
final class FileSaveStorage {
  private static final String SUBDIR = "EasyHub";
  private static final String PART_SUFFIX = ".part";

  private FileSaveStorage() {}

  /** The platform side of one session. */
  static final class Sink {
    String name;
    String mime;
    Uri uri; // API 29+: the MediaStore entry
    File part; // below API 29: the temp file
    File file; // below API 29: the published file
    FileOutputStream out;

    void discard(ContentResolver resolver) {
      closeQuietly();
      if (uri != null) {
        try {
          resolver.delete(uri, null, null);
        } catch (RuntimeException ignored) {
          // Already gone.
        }
      }
      if (part != null && !part.delete()) part.deleteOnExit();
    }

    void closeQuietly() {
      if (out == null) return;
      try {
        out.close();
      } catch (IOException ignored) {
        // Closing a failed stream.
      }
      out = null;
    }
  }

  static boolean usesMediaStore() {
    return Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q;
  }

  static void open(Context context, Sink sink, long size) throws IOException {
    if (usesMediaStore()) openMediaStore(context.getContentResolver(), sink);
    else openAppFile(context, sink, size);
  }

  static String publish(Context context, Sink sink) throws IOException {
    return usesMediaStore() ? publishMediaStore(context.getContentResolver(), sink) : publishAppFile(context, sink);
  }

  private static void openMediaStore(ContentResolver resolver, Sink sink) throws IOException {
    Uri uri;
    try {
      uri = insertPending(resolver, sink.name, sink.mime);
    } catch (IllegalArgumentException e) {
      // MediaStore refused the name / mime pairing: keep the bytes, drop the type.
      sink.mime = "application/octet-stream";
      uri = insertPending(resolver, sink.name, sink.mime);
    }
    if (uri == null) throw new IOException("MediaStore insert failed");
    sink.uri = uri;
    ParcelFileDescriptor fd = resolver.openFileDescriptor(uri, "w");
    if (fd == null) throw new IOException("no file descriptor");
    sink.out = new ParcelFileDescriptor.AutoCloseOutputStream(fd);
  }

  private static Uri insertPending(ContentResolver resolver, String name, String mime) {
    ContentValues values = new ContentValues();
    values.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
    values.put(MediaStore.MediaColumns.MIME_TYPE, mime);
    values.put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/" + SUBDIR);
    values.put(MediaStore.MediaColumns.IS_PENDING, 1);
    return resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
  }

  private static File appDir(Context context) throws IOException {
    File dir = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);
    if (dir == null || (!dir.isDirectory() && !dir.mkdirs())) throw new IOException("no storage");
    return dir;
  }

  private static void openAppFile(Context context, Sink sink, long size) throws IOException {
    File dir = appDir(context);
    // The quota is the declared size: refuse up front when the disk is short.
    if (dir.getUsableSpace() < size) throw new IOException("not enough space");
    sink.part = File.createTempFile(".easyhub-", PART_SUFFIX, dir);
    sink.out = new FileOutputStream(sink.part);
  }

  /** IS_PENDING=0; MediaStore may have de-duplicated the name. */
  private static String publishMediaStore(ContentResolver resolver, Sink sink) throws IOException {
    ContentValues values = new ContentValues();
    values.put(MediaStore.MediaColumns.IS_PENDING, 0);
    if (resolver.update(sink.uri, values, null, null) < 1) throw new IOException("publish failed");
    try (Cursor cursor =
        resolver.query(sink.uri, new String[] {MediaStore.MediaColumns.DISPLAY_NAME}, null, null, null)) {
      if (cursor != null && cursor.moveToFirst() && cursor.getString(0) != null) return cursor.getString(0);
    }
    return sink.name;
  }

  private static String publishAppFile(Context context, Sink sink) throws IOException {
    File dir = appDir(context);
    for (int n = 0; n < 1000; n++) {
      File target = new File(dir, n == 0 ? sink.name : FileSaveSessions.numberedName(sink.name, n));
      if (target.exists()) continue;
      if (!sink.part.renameTo(target)) throw new IOException("rename failed");
      sink.part = null;
      sink.file = target;
      return target.getName();
    }
    throw new IOException("no free name");
  }

  static void cleanStale(Context context) {
    if (usesMediaStore()) {
      ContentResolver resolver = context.getContentResolver();
      Uri collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI;
      try (Cursor cursor =
          resolver.query(
              collection,
              new String[] {MediaStore.MediaColumns._ID},
              MediaStore.MediaColumns.OWNER_PACKAGE_NAME + "=? AND " + MediaStore.MediaColumns.IS_PENDING + "=1",
              new String[] {context.getPackageName()},
              null)) {
        while (cursor != null && cursor.moveToNext()) {
          try {
            resolver.delete(ContentUris.withAppendedId(collection, cursor.getLong(0)), null, null);
          } catch (RuntimeException ignored) {
            // Best effort.
          }
        }
      } catch (RuntimeException ignored) {
        // Best effort.
      }
      return;
    }
    try {
      File[] stale = appDir(context).listFiles((dir, name) -> name.endsWith(PART_SUFFIX));
      if (stale != null) {
        for (File file : stale) {
          if (!file.delete()) file.deleteOnExit();
        }
      }
    } catch (IOException ignored) {
      // No storage, nothing to clean.
    }
  }
}
