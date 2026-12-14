import { execFile } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { promisify } from 'node:util';
import { buildChimeNotes, clampChimeVolume } from '../shared/notification-chime';

const execute = promisify(execFile);

// WHY: Standard 44.1 kHz 16-bit mono PCM matches OS audio mixers without resampling artifacts.
const CHIME_WAV_SAMPLE_RATE = 44_100;
// WHY: Short fade-in prevents click transients in the synthesized PCM chime fallback.
const CHIME_WAV_ATTACK_SEC = 0.012;

// Win32/Electron toasts cannot use an arbitrary WAV as toast audio, so it plays in Windows' SYSTEM notification audio session.
const WINDOWS_SOUND = String.raw`
$ErrorActionPreference = 'Stop'
function Skip([string] $reason) {
  @{ status = 'suppressed'; reason = $reason } | ConvertTo-Json -Compress
  exit 0
}
[void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
$manager = [Windows.UI.Notifications.ToastNotificationManager]::GetDefault()
if ($manager.NotificationMode.ToString() -ne 'Unrestricted') { Skip 'do-not-disturb' }
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($env:EASYHUB_NOTIFICATION_APP_ID)
if ($notifier.Setting.ToString() -ne 'Enabled') { Skip 'notifications-disabled' }
$settings = 'HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings'
$globalSound = [Microsoft.Win32.Registry]::GetValue($settings, 'NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND', $null)
if ($null -ne $globalSound -and $globalSound -eq 0) { Skip 'global-sound-disabled' }
$appSettings = $settings + '\' + $env:EASYHUB_NOTIFICATION_APP_ID
$sound = [Microsoft.Win32.Registry]::GetValue($appSettings, 'SoundFile', $null)
if ($null -ne $sound -and [string]$sound -eq '') { Skip 'app-sound-disabled' }
$banner = [Microsoft.Win32.Registry]::GetValue($appSettings, 'ShowBanner', $null)
if ($null -ne $banner -and $banner -eq 0) { Skip 'banner-disabled' }
$scheme = [Microsoft.Win32.Registry]::GetValue('HKEY_CURRENT_USER\AppEvents\Schemes', '', $null)
if ($scheme -eq '.None') { Skip 'no-sounds-scheme' }
$defaultSound = [Microsoft.Win32.Registry]::GetValue('HKEY_CURRENT_USER\AppEvents\Schemes\Apps\.Default\Notification.Default\.Current', '', $null)
if ($null -ne $defaultSound -and [string]$defaultSound -eq '') { Skip 'notification-event-muted' }
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class EasyHubNotificationAudio {
  [DllImport("winmm.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  public static extern bool PlaySound(string sound, IntPtr module, uint flags);
  [DllImport("winmm.dll")]
  public static extern uint waveOutGetNumDevs();
  [DllImport("shell32.dll")]
  public static extern int SHQueryUserNotificationState(out int state);
}
'@
$state = 0
$hr = [EasyHubNotificationAudio]::SHQueryUserNotificationState([ref]$state)
if ($hr -ne 0) { throw "Notification state query failed: $hr" }
if ($state -ne 5) { Skip 'desktop-not-accepting-notifications' }
if ($env:EASYHUB_NOTIFICATION_SOUND_CHECK_ONLY -eq '1') {
  @{ status = 'allowed' } | ConvertTo-Json -Compress
  exit 0
}
# PlaySound has no output to open without a wave device and then only returns FALSE: a named
# condition (all outputs unplugged/disabled), not a playback fault.
if ([EasyHubNotificationAudio]::waveOutGetNumDevs() -eq 0) { Skip 'no-audio-output-device' }
# SND_SYSTEM | SND_FILENAME | SND_NODEFAULT, synchronous until the short WAV ends.
if (-not [EasyHubNotificationAudio]::PlaySound($env:EASYHUB_NOTIFICATION_SOUND_FILE, [IntPtr]::Zero, 0x00220002)) {
  throw "Notification sound playback failed: PlaySound refused $env:EASYHUB_NOTIFICATION_SOUND_FILE (exists: $(Test-Path -LiteralPath $env:EASYHUB_NOTIFICATION_SOUND_FILE))"
}
@{ status = 'played' } | ConvertTo-Json -Compress
`;

export function notificationSoundPath(input: { packaged: boolean; resourcesPath: string; appPath: string }): string {
  const root = input.packaged
    ? join(input.resourcesPath, 'app.asar.unpacked', 'out', 'renderer')
    : join(input.appPath, 'src', 'renderer', 'public');
  return join(root, 'notification-sounds', 'soft-rise.wav');
}

/** Synthesizes an asset-free 16-bit mono PCM WAV buffer from the Web Audio chime schedule. */
export function synthesizeChimeWavBuffer(options: {
  ok?: boolean;
  volume?: number;
  sampleRate?: number;
} = {}): Buffer {
  const sampleRate = Math.max(8_000, Math.min(96_000, Math.round(options.sampleRate ?? CHIME_WAV_SAMPLE_RATE)));
  const notes = buildChimeNotes({ ok: options.ok, volume: clampChimeVolume(options.volume) });
  const totalSec = notes.reduce((max, note) => Math.max(max, note.startSec + note.durationSec), 0);
  const frameCount = Math.max(1, Math.ceil(totalSec * sampleRate));
  const dataBytes = frameCount * 2;
  const wav = Buffer.alloc(44 + dataBytes);

  wav.write('RIFF', 0, 'ascii');
  wav.writeUInt32LE(36 + dataBytes, 4);
  wav.write('WAVE', 8, 'ascii');
  wav.write('fmt ', 12, 'ascii');
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(sampleRate, 24);
  wav.writeUInt32LE(sampleRate * 2, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write('data', 36, 'ascii');
  wav.writeUInt32LE(dataBytes, 40);

  for (let frame = 0; frame < frameCount; frame += 1) {
    const t = frame / sampleRate;
    let mixed = 0;
    for (const note of notes) {
      if (t < note.startSec || t > note.startSec + note.durationSec) continue;
      const local = t - note.startSec;
      const attack = Math.min(CHIME_WAV_ATTACK_SEC, note.durationSec * 0.25);
      const env =
        local < attack
          ? local / Math.max(attack, 1e-6)
          : Math.exp((-6 * (local - attack)) / Math.max(note.durationSec - attack, 1e-6));
      mixed += Math.sin(2 * Math.PI * note.frequencyHz * local) * note.peakGain * env;
    }
    const clamped = Math.max(-1, Math.min(1, mixed));
    wav.writeInt16LE(Math.round(clamped * 32767), 44 + frame * 2);
  }
  return wav;
}

/** The notification WAV at `volume` percent: 16-bit PCM samples scaled and
 *  clamped into a cached copy under `directory`; 100% is the source itself.
 *  Falls back to synthesized chime PCM if the WAV asset is missing on disk. */
export function scaledNotificationSound(
  sourcePath: string,
  volume: number,
  directory: string,
  options: { ok?: boolean } = {}
): string {
  const hasSource = existsSync(sourcePath);
  if (hasSource && volume === 100) return sourcePath;
  const suffix = hasSource ? `${basename(sourcePath, '.wav')}-${volume}` : `chime-${options.ok === false ? 'error' : 'ok'}-${volume}`;
  const target = join(directory, `${suffix}.wav`);
  if (existsSync(target)) return target;
  if (!hasSource) {
    mkdirSync(directory, { recursive: true });
    const temporary = `${target}.${process.pid}.tmp`;
    writeFileSync(temporary, synthesizeChimeWavBuffer({ ok: options.ok, volume }));
    renameSync(temporary, target);
    return target;
  }
  const wav = readFileSync(sourcePath);
  let bits = 0;
  for (let offset = 12; offset + 8 <= wav.length; ) {
    const id = wav.toString('ascii', offset, offset + 4);
    const size = wav.readUInt32LE(offset + 4);
    const body = offset + 8;
    if (id === 'fmt ') {
      if (wav.readUInt16LE(body) !== 1) throw new Error('Notification sound must be PCM');
      bits = wav.readUInt16LE(body + 14);
    } else if (id === 'data') {
      if (bits !== 16) throw new Error('Notification sound must be 16-bit PCM');
      const end = Math.min(body + size, wav.length);
      for (let index = body; index + 1 < end; index += 2) {
        const sample = Math.round((wav.readInt16LE(index) * volume) / 100);
        wav.writeInt16LE(Math.max(-32768, Math.min(32767, sample)), index);
      }
      mkdirSync(directory, { recursive: true });
      const temporary = `${target}.${process.pid}.tmp`;
      writeFileSync(temporary, wav);
      renameSync(temporary, target);
      return target;
    }
    offset = body + size + (size & 1);
  }
  throw new Error('Notification sound has no PCM data');
}

export async function playWindowsNotificationSound(
  filePath: string,
  checkOnly = false,
  appId = 'io.easyhub.desktop'
): Promise<string> {
  const { stdout } = await execute(
    'powershell.exe',
    [
      '-NoLogo',
      '-NoProfile',
      '-NonInteractive',
      '-EncodedCommand',
      Buffer.from(WINDOWS_SOUND, 'utf16le').toString('base64'),
    ],
    {
      windowsHide: true,
      timeout: 8_000,
      maxBuffer: 16 * 1024,
      env: {
        ...process.env,
        EASYHUB_NOTIFICATION_APP_ID: appId,
        EASYHUB_NOTIFICATION_SOUND_FILE: filePath,
        EASYHUB_NOTIFICATION_SOUND_CHECK_ONLY: checkOnly ? '1' : '0',
      },
    }
  );
  const result = JSON.parse(stdout.trim()) as { status: string; reason?: string };
  if (!['allowed', 'played', 'suppressed'].includes(result.status))
    throw new Error('Invalid notification sound result');
  return result.reason ? `${result.status}:${result.reason}` : result.status;
}
