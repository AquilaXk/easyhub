package io.easyhub.app;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.media.MediaMuxer;
import android.media.MediaRecorder;
import android.os.Build;
import android.util.Base64;
import androidx.core.content.ContextCompat;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import org.json.JSONObject;

/**
 * The composer's dictation recorder (renderer native-dictation.ts). Captures on finger-down via
 * AudioRecord, pauses background audio focus while recording, preserves partial audio on incoming
 * calls or app switches, and supports both AAC-in-MP4 and standards-compliant RIFF/WAVE PCM16
 * encoding.
 *
 * <p>Calls (JSON replies): `startDictation {take, format?}` → true once capturing, `stopDictation
 * {take}` → `{data, mimeType}` or null without audio, `cancelDictation {take}` → true. While
 * capturing, `easyhubnativedictation` events carry `{take, type: "level", level}`, `{take, type:
 * "interrupted", data, mimeType}` when interrupted with partial audio preserved, and `{take, type:
 * "ended"}` when the mic stops on its own.
 */
final class EasyHubDictation {
  interface Reply {
    void send(String resultJson);
  }

  interface Events {
    void emit(JSONObject detail);
  }

  private static final int RATE = 16_000;
  private static final int CHANNELS = 1;
  private static final int BITS_PER_SAMPLE = 16;
  private static final int BLOCK_BYTES = RATE / 25 * 2;
  // The page stops a take at 120 s; this only bounds memory when it never does.
  private static final int MAX_BYTES = RATE * 2 * 130;

  private static final class Take {
    final int id;
    final String format;
    final AudioRecord record;
    final ByteArrayOutputStream pcm = new ByteArrayOutputStream();
    volatile boolean running = true;
    Thread reader;

    Take(int id, String format, AudioRecord record) {
      this.id = id;
      this.format = format;
      this.record = record;
    }
  }

  private static final class PreservedTake {
    final int id;
    final String payloadJson;

    PreservedTake(int id, String payloadJson) {
      this.id = id;
      this.payloadJson = payloadJson;
    }
  }

  private final Context context;
  private final Events events;
  private final ExecutorService executor =
      Executors.newSingleThreadExecutor(runnable -> new Thread(runnable, "easyhub-dictation"));
  private final AudioManager.OnAudioFocusChangeListener focusListener =
      focusChange -> {
        if (focusChange == AudioManager.AUDIOFOCUS_LOSS
            || focusChange == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
          interrupt();
        }
      };

  // Touched on the executor only.
  private Take active;
  private PreservedTake preserved;
  private AudioFocusRequest focusRequest;

  EasyHubDictation(Context context, Events events) {
    this.context = context;
    this.events = events;
  }

  static boolean handles(String method) {
    switch (method) {
      case "startDictation":
      case "stopDictation":
      case "cancelDictation":
        return true;
      default:
        return false;
    }
  }

  /** `reply` receives the JSON result off the UI thread; the call never throws. */
  void handle(String method, JSONObject args, Reply reply) {
    int take = args.optInt("take", -1);
    String format = args.optString("format", "wav");
    try {
      executor.execute(
          () -> {
            String result;
            try {
              switch (method) {
                case "startDictation":
                  result = start(take, format) ? "true" : "false";
                  break;
                case "stopDictation":
                  result = stop(take);
                  break;
                default:
                  result = cancel(take) ? "true" : "false";
              }
            } catch (Exception e) {
              result = "null";
            }
            reply.send(result);
          });
    } catch (RejectedExecutionException e) {
      reply.send("null");
    }
  }

  /** Incoming call or app switch: stop capture cleanly and preserve partial audio for transcription. */
  void interrupt() {
    try {
      executor.execute(this::interruptActive);
    } catch (RejectedExecutionException ignored) {
      // Already closed.
    }
  }

  /** The page that owned the take is gone: its mic and audio focus are released. */
  void reset() {
    try {
      executor.execute(
          () -> {
            if (active != null) finish(active);
            active = null;
            preserved = null;
            abandonAudioFocus();
          });
    } catch (RejectedExecutionException ignored) {
      // Already closed.
    }
  }

  void close() {
    reset();
    executor.shutdown();
  }

  private void requestAudioFocus() {
    AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
    if (audio == null) return;
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      AudioAttributes attrs =
          new AudioAttributes.Builder()
              .setUsage(AudioAttributes.USAGE_ASSISTANT)
              .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
              .build();
      focusRequest =
          new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
              .setAudioAttributes(attrs)
              .setOnAudioFocusChangeListener(focusListener)
              .build();
      audio.requestAudioFocus(focusRequest);
    } else {
      @SuppressWarnings("deprecation")
      int ignored =
          audio.requestAudioFocus(
              focusListener,
              AudioManager.STREAM_MUSIC,
              AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE);
    }
  }

  private void abandonAudioFocus() {
    AudioManager audio = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
    if (audio == null) return;
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      if (focusRequest != null) {
        audio.abandonAudioFocusRequest(focusRequest);
        focusRequest = null;
      }
    } else {
      @SuppressWarnings("deprecation")
      int ignored = audio.abandonAudioFocus(focusListener);
    }
  }

  private boolean start(int id, String format) {
    if (ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO)
        != PackageManager.PERMISSION_GRANTED) return false;
    if (active != null) {
      finish(active);
      active = null;
      abandonAudioFocus();
    }
    preserved = null;
    int minimum =
        AudioRecord.getMinBufferSize(
            RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
    if (minimum <= 0) return false;
    requestAudioFocus();
    AudioRecord record =
        new AudioRecord(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
            Math.max(minimum, BLOCK_BYTES * 2));
    if (record.getState() != AudioRecord.STATE_INITIALIZED) {
      record.release();
      abandonAudioFocus();
      return false;
    }
    try {
      record.startRecording();
    } catch (IllegalStateException e) {
      record.release();
      abandonAudioFocus();
      return false;
    }
    if (record.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) {
      record.release();
      abandonAudioFocus();
      return false;
    }
    Take take = new Take(id, format, record);
    take.reader = new Thread(() -> capture(take), "easyhub-dictation-capture");
    take.reader.start();
    active = take;
    return true;
  }

  private void capture(Take take) {
    byte[] block = new byte[BLOCK_BYTES];
    while (take.running) {
      int read = take.record.read(block, 0, block.length);
      if (read < 0) {
        if (take.running) emit(take.id, "ended", -1);
        return;
      }
      if (read == 0) continue;
      if (take.pcm.size() < MAX_BYTES) take.pcm.write(block, 0, read);
      emit(take.id, "level", rms(block, read));
    }
  }

  private void interruptActive() {
    Take take = active;
    if (take == null) return;
    active = null;
    byte[] pcm = finish(take);
    abandonAudioFocus();
    if (pcm.length < 2) {
      emit(take.id, "ended", -1);
      return;
    }
    try {
      JSONObject encoded = encodePayload(pcm, take.format);
      preserved = new PreservedTake(take.id, encoded.toString());
      JSONObject detail =
          new JSONObject()
              .put("take", take.id)
              .put("type", "interrupted")
              .put("data", encoded.getString("data"))
              .put("mimeType", encoded.getString("mimeType"));
      events.emit(detail);
    } catch (Exception ignored) {
      emit(take.id, "ended", -1);
    }
  }

  private String stop(int id) throws Exception {
    if (preserved != null && preserved.id == id) {
      String payload = preserved.payloadJson;
      preserved = null;
      return payload;
    }
    Take take = active;
    if (take == null || take.id != id) return "null";
    active = null;
    byte[] pcm = finish(take);
    abandonAudioFocus();
    if (pcm.length < 2) return "null";
    return encodePayload(pcm, take.format).toString();
  }

  private JSONObject encodePayload(byte[] pcm, String format) throws Exception {
    if ("aac".equalsIgnoreCase(format) || "m4a".equalsIgnoreCase(format)) {
      File out = File.createTempFile("dictation-", ".m4a", context.getCacheDir());
      try {
        encodeAac(pcm, out);
        byte[] m4a = readAll(out);
        if (m4a.length > 0) {
          return new JSONObject()
              .put("data", Base64.encodeToString(m4a, Base64.NO_WRAP))
              .put("mimeType", "audio/mp4");
        }
      } catch (Exception ignored) {
        // Fall back to standards-compliant PCM16 WAV when hardware/software AAC fails.
      } finally {
        if (!out.delete()) out.deleteOnExit();
      }
    }
    byte[] wav = encodeWav(pcm);
    return new JSONObject()
        .put("data", Base64.encodeToString(wav, Base64.NO_WRAP))
        .put("mimeType", "audio/wav");
  }

  /** Standards-compliant 16 kHz mono 16-bit PCM RIFF/WAVE container. */
  static byte[] encodeWav(byte[] pcm) {
    int dataLen = pcm.length & ~1;
    int byteRate = RATE * CHANNELS * (BITS_PER_SAMPLE / 8);
    int blockAlign = CHANNELS * (BITS_PER_SAMPLE / 8);
    ByteBuffer buf = ByteBuffer.allocate(44 + dataLen).order(ByteOrder.LITTLE_ENDIAN);
    buf.put((byte) 'R').put((byte) 'I').put((byte) 'F').put((byte) 'F');
    buf.putInt(36 + dataLen);
    buf.put((byte) 'W').put((byte) 'A').put((byte) 'V').put((byte) 'E');
    buf.put((byte) 'f').put((byte) 'm').put((byte) 't').put((byte) ' ');
    buf.putInt(16);
    buf.putShort((short) 1); // PCM
    buf.putShort((short) CHANNELS);
    buf.putInt(RATE);
    buf.putInt(byteRate);
    buf.putShort((short) blockAlign);
    buf.putShort((short) BITS_PER_SAMPLE);
    buf.put((byte) 'd').put((byte) 'a').put((byte) 't').put((byte) 'a');
    buf.putInt(dataLen);
    buf.put(pcm, 0, dataLen);
    return buf.array();
  }

  private boolean cancel(int id) {
    if (preserved != null && preserved.id == id) {
      preserved = null;
      return true;
    }
    if (active == null || active.id != id) return false;
    finish(active);
    active = null;
    abandonAudioFocus();
    return true;
  }

  private static byte[] finish(Take take) {
    take.running = false;
    try {
      take.record.stop();
    } catch (IllegalStateException ignored) {
      // Never started or already stopped.
    }
    try {
      take.reader.join();
    } catch (InterruptedException e) {
      Thread.currentThread().interrupt();
    }
    take.record.release();
    return take.pcm.toByteArray();
  }

  private void emit(int take, String type, double level) {
    try {
      JSONObject detail = new JSONObject().put("take", take).put("type", type);
      if (level >= 0) detail.put("level", level);
      events.emit(detail);
    } catch (Exception ignored) {
      // The page is gone.
    }
  }

  /** Same scale as the page's own meter: RMS of samples in [-1, 1]. */
  private static double rms(byte[] block, int length) {
    int samples = length / 2;
    if (samples == 0) return 0;
    double sum = 0;
    for (int i = 0; i + 1 < length; i += 2) {
      double sample = (short) ((block[i] & 0xff) | (block[i + 1] << 8)) / 32768.0;
      sum += sample * sample;
    }
    return Math.sqrt(sum / samples);
  }

  /** 16 kHz mono PCM16 to AAC-LC in MP4, a container the host's transcription already reads. */
  private static void encodeAac(byte[] pcm, File out) throws IOException {
    MediaFormat format = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, RATE, 1);
    format.setInteger(MediaFormat.KEY_AAC_PROFILE, MediaCodecInfo.CodecProfileLevel.AACObjectLC);
    format.setInteger(MediaFormat.KEY_BIT_RATE, 32_000);
    format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 16_384);
    MediaCodec codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_AAC);
    MediaMuxer muxer = null;
    try {
      codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
      codec.start();
      muxer = new MediaMuxer(out.getPath(), MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
      MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
      int track = -1;
      int offset = 0;
      boolean inputDone = false;
      long waitUs = 0;
      while (true) {
        boolean progressed = false;
        if (!inputDone) {
          int input = codec.dequeueInputBuffer(0);
          if (input >= 0) {
            progressed = true;
            ByteBuffer buffer = codec.getInputBuffer(input);
            buffer.clear();
            int size = Math.min(buffer.remaining(), pcm.length - offset) & ~1;
            buffer.put(pcm, offset, size);
            long presentationUs = (offset / 2) * 1_000_000L / RATE;
            offset += size;
            inputDone = offset >= pcm.length - 1;
            codec.queueInputBuffer(
                input,
                0,
                size,
                presentationUs,
                inputDone ? MediaCodec.BUFFER_FLAG_END_OF_STREAM : 0);
          }
        }
        for (int output;
            (output = codec.dequeueOutputBuffer(info, waitUs)) != MediaCodec.INFO_TRY_AGAIN_LATER;
            waitUs = 0) {
          progressed = true;
          if (output == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
            track = muxer.addTrack(codec.getOutputFormat());
            muxer.start();
          } else if (output >= 0) {
            ByteBuffer encoded = codec.getOutputBuffer(output);
            boolean config = (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0;
            if (!config && info.size > 0 && track >= 0) {
              encoded.position(info.offset);
              encoded.limit(info.offset + info.size);
              muxer.writeSampleData(track, encoded, info);
            }
            codec.releaseOutputBuffer(output, false);
            if ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
              muxer.stop();
              return;
            }
          }
        }
        waitUs = progressed ? 0 : 10_000;
      }
    } finally {
      codec.release();
      if (muxer != null) muxer.release();
    }
  }

  private static byte[] readAll(File file) throws IOException {
    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
    try (InputStream in = new FileInputStream(file)) {
      byte[] chunk = new byte[16_384];
      for (int read; (read = in.read(chunk)) > 0; ) bytes.write(chunk, 0, read);
    }
    return bytes.toByteArray();
  }
}
