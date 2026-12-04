// Windows DPAPI (current-user scope) through the Windows PowerShell that ships with Windows, so the
// desktop adds no native binary. The blobs go in on stdin and the plaintext comes back on stdout as
// one base64 line per blob; nothing secret is placed in an argument or an environment variable.
import { spawn } from 'node:child_process';
import { join } from 'node:path';

/** Unwraps each DPAPI blob; an entry is undefined when that blob did not unprotect. */
export type DpapiUnprotect = (blobs: readonly Buffer[]) => Promise<Array<Buffer | undefined>>;

export const DPAPI_BATCH_SIZE = 500;
export const DPAPI_TIMEOUT_MS = 30_000;
/** Bounds one whole call however many batches it takes. */
export const DPAPI_TOTAL_TIMEOUT_MS = 120_000;
/** Bounds both directions of one call. A plaintext is never longer than its blob. */
export const DPAPI_MAX_STDIO_BYTES = 16 * 1024 * 1024;

const SCRIPT = `
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$out = [Console]::Out
while ($null -ne ($line = [Console]::In.ReadLine())) {
  $result = ''
  try {
    $blob = [Convert]::FromBase64String($line.Trim())
    $plain = [System.Security.Cryptography.ProtectedData]::Unprotect($blob, $null, [System.Security.Cryptography.DataProtectionScope]::CurrentUser)
    $result = [Convert]::ToBase64String($plain)
  } catch { }
  $out.WriteLine($result)
}
$out.Flush()
`;

type SpawnProcess = typeof spawn;

export interface PowerShellDpapiOptions {
  /** Test seam: the process launcher. */
  spawnProcess?: SpawnProcess;
  systemRoot?: string;
  timeoutMs?: number;
  totalTimeoutMs?: number;
}

export function createPowerShellDpapi(options: PowerShellDpapiOptions = {}): DpapiUnprotect {
  const spawnProcess = options.spawnProcess ?? spawn;
  const systemRoot = options.systemRoot ?? String(process.env.SystemRoot || 'C:\\Windows');
  const powershell = join(systemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  const batchTimeoutMs = options.timeoutMs ?? DPAPI_TIMEOUT_MS;
  const totalTimeoutMs = options.totalTimeoutMs ?? DPAPI_TOTAL_TIMEOUT_MS;
  const encodedScript = Buffer.from(SCRIPT, 'utf16le').toString('base64');

  const runBatch = (blobs: readonly Buffer[], timeoutMs: number): Promise<Array<Buffer | undefined>> =>
    new Promise((resolve, reject) => {
      const input = Buffer.from(`${blobs.map((blob) => blob.toString('base64')).join('\n')}\n`, 'ascii');
      if (input.length > DPAPI_MAX_STDIO_BYTES) {
        reject(new Error('Too much data to unprotect at once.'));
        return;
      }
      const child = spawnProcess(powershell, ['-NoProfile', '-NonInteractive', '-EncodedCommand', encodedScript], {
        windowsHide: true,
        stdio: ['pipe', 'pipe', 'pipe'],
      });
      const stdout: Buffer[] = [];
      let stdoutBytes = 0;
      let settled = false;
      const finish = (error: Error | undefined, value?: Array<Buffer | undefined>) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        input.fill(0);
        for (const chunk of stdout) chunk.fill(0);
        if (error) reject(error);
        else resolve(value ?? []);
      };
      const timer = setTimeout(() => {
        child.kill();
        finish(new Error('Windows data protection timed out.'));
      }, timeoutMs);
      child.once('error', (error) => finish(error));
      child.stdout?.on('data', (chunk: Buffer) => {
        stdoutBytes += chunk.length;
        if (stdoutBytes > DPAPI_MAX_STDIO_BYTES) {
          child.kill();
          finish(new Error('Windows data protection returned too much data.'));
          return;
        }
        stdout.push(chunk);
      });
      // PowerShell's error stream is not read: it can only describe a failure the exit code already reports.
      child.stderr?.resume();
      child.once('close', (code) => {
        if (settled) return;
        if (code !== 0) {
          finish(new Error(`Windows data protection failed (exit ${code ?? 'signal'}).`));
          return;
        }
        const output = Buffer.concat(stdout);
        const lines = output.toString('ascii').split(/\r?\n/);
        output.fill(0);
        // The output ends with a line break: one line per blob, then an empty remainder.
        if (lines.pop() !== '' || lines.length !== blobs.length) {
          finish(new Error('Windows data protection returned an unexpected result.'));
          return;
        }
        finish(
          undefined,
          lines.map((line) => (line ? Buffer.from(line, 'base64') : undefined))
        );
      });
      child.stdin?.on('error', () => undefined);
      child.stdin?.end(input);
    });

  return async (blobs) => {
    const results: Array<Buffer | undefined> = [];
    const deadline = Date.now() + totalTimeoutMs;
    for (let start = 0; start < blobs.length; start += DPAPI_BATCH_SIZE) {
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new Error('Windows data protection timed out.');
      results.push(
        ...(await runBatch(blobs.slice(start, start + DPAPI_BATCH_SIZE), Math.min(batchTimeoutMs, remaining)))
      );
    }
    return results;
  };
}
