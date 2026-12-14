'use strict';

const childProcess = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const { runSync, secretsDir, writeOwnerOnlyAtomicSync } = require('./common.cjs');

// On PS 5.1 Add-Type loads System.Security; without it ProtectedData is TypeNotFound and the host exits 0 with empty stdout.
const PS_PROTECT = [
  'Add-Type -AssemblyName System.Security -ErrorAction SilentlyContinue;',
  '[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;',
  '$bytes = [Convert]::FromBase64String(([Console]::In.ReadToEnd()).Trim());',
  '$scope = [System.Security.Cryptography.DataProtectionScope]::CurrentUser;',
  '$enc = [System.Security.Cryptography.ProtectedData]::Protect($bytes, $null, $scope);',
  '[Convert]::ToBase64String($enc)',
].join(' ');

const PS_UNPROTECT = [
  'Add-Type -AssemblyName System.Security -ErrorAction SilentlyContinue;',
  '[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;',
  '$b64 = $args[0];',
  '$enc = [Convert]::FromBase64String($b64);',
  '$scope = [System.Security.Cryptography.DataProtectionScope]::CurrentUser;',
  '$dec = [System.Security.Cryptography.ProtectedData]::Unprotect($enc, $null, $scope);',
  '[System.Text.Encoding]::UTF8.GetString($dec)',
].join(' ');

// powershell.exe CreateProcess is a synchronous multi-hundred-ms call (AV scanning), so one host decrypts every ciphertext.
// Accounts and ciphertexts travel via stdin; values return base64-wrapped.
const PS_UNPROTECT_BATCH = [
  'Add-Type -AssemblyName System.Security -ErrorAction SilentlyContinue;',
  '[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;',
  '$scope = [System.Security.Cryptography.DataProtectionScope]::CurrentUser;',
  'while (($line = [Console]::In.ReadLine()) -ne $null) {',
  '  $parts = $line.Split("|", 2);',
  '  if ($parts.Count -lt 2) { continue }',
  '  try {',
  '    $enc = [Convert]::FromBase64String($parts[1]);',
  '    $dec = [System.Security.Cryptography.ProtectedData]::Unprotect($enc, $null, $scope);',
  '    [Console]::Out.WriteLine($parts[0] + "|" + [Convert]::ToBase64String($dec));',
  '  } catch {}',
  '}',
].join(' ');

// PS 5.1(powershell.exe) first: pwsh(PS 7) does not auto-load ProtectedData assembly,
// so DPAPI calls silently fail there. Windows always ships powershell.exe.
function resolvePowershellExe() {
  const sysRoot = process.env.SystemRoot || process.env.windir;
  if (!sysRoot) {
    throw new Error('[keychain] cannot resolve SystemRoot to locate powershell.exe for DPAPI');
  }
  return path.join(sysRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
}

function powershellEnv() {
  const env = {};
  for (const key of ['SystemRoot', 'windir', 'PATH', 'PATHEXT', 'TEMP', 'TMP', 'USERPROFILE']) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  return env;
}

function dpApiFile(account) {
  return path.join(secretsDir(), `${account}.dpapi`);
}

function createWin32Backend({ timeoutMs, ttlMs, cache }) {
  const dpapiExists = new Map();

  function noteExists(account, exists) {
    if (dpapiExists.size === 0) queueMicrotask(() => dpapiExists.clear());
    dpapiExists.set(account, exists);
  }

  function hasCachedAbsence(account) {
    return dpapiExists.get(account) === false;
  }

  function deleteExistsCache(account) {
    dpapiExists.delete(account);
  }

  function dpApiFileExists(account) {
    const known = dpapiExists.get(account);
    if (known !== undefined) return known;
    const exists = fs.existsSync(dpApiFile(account));
    noteExists(account, exists);
    return exists;
  }

  function powershell(script, input = null) {
    const exe = resolvePowershellExe();
    const profiled = /^(1|true|yes|on)$/i.test(String(process.env.EASYHUB_BOOT_PROFILE || ''));
    const startedAt = profiled ? Date.now() : 0;
    const r = runSync(exe, ['-NonInteractive', '-NoProfile', '-Command', script], {
      timeout: timeoutMs,
      env: powershellEnv(),
      ...(input == null ? {} : { input, stdio: ['pipe', 'pipe', 'pipe'] }),
    });
    if (profiled) {
      const caller = (new Error().stack || '')
        .split('\n')
        .slice(2, 5)
        .map((line) => line.trim().replace(/\s+/g, '_'))
        .join('<-');
      try {
        process.stderr.write(`[easyhub-boot] keychain:sync-powershell ms=${Date.now() - startedAt} by=${caller}\n`);
      } catch {}
    }
    if (r.error && r.error.code === 'ETIMEDOUT') {
      throw new Error(`[keychain] PowerShell DPAPI command timed out after ${timeoutMs}ms (host: ${exe})`);
    }
    if (r.error && r.error.code === 'ENOENT') {
      throw new Error(`[keychain] PowerShell not found: ${exe}`);
    }
    return r;
  }

  function powershellAsync(script, input = null) {
    return new Promise((resolve) => {
      let child;
      try {
        child = childProcess.spawn(resolvePowershellExe(), ['-NonInteractive', '-NoProfile', '-Command', script], {
          env: powershellEnv(),
          shell: false,
          windowsHide: true,
          stdio: [input == null ? 'ignore' : 'pipe', 'pipe', 'pipe'],
          timeout: timeoutMs,
        });
      } catch (error) {
        resolve({ status: null, stdout: '', stderr: '', error });
        return;
      }

      let stdout = '';
      let stderr = '';
      let settled = false;
      child.stdout.setEncoding('utf8');
      child.stderr.setEncoding('utf8');
      child.stdout.on('data', (chunk) => {
        stdout += chunk;
      });
      child.stderr.on('data', (chunk) => {
        stderr += chunk;
      });
      const finish = (status, error = null) => {
        if (settled) return;
        settled = true;
        resolve({ status, stdout, stderr, error });
      };
      child.once('error', (error) => finish(null, error));
      child.once('close', (status) => finish(status));
      if (input != null) {
        child.stdin.on('error', () => {
          /* child exited early — close() reports it */
        });
        child.stdin.end(input);
      }
    });
  }

  function get(account) {
    const file = dpApiFile(account);
    let b64;
    try {
      b64 = fs.readFileSync(file, 'utf8').trim();
    } catch (error) {
      // One call, not an existence check and then a read: each is a main-thread
      // disk access.
      if (error?.code === 'ENOENT') return null;
      throw error;
    }
    if (!b64) throw new Error(`[keychain] DPAPI ciphertext file is empty: ${file}`);
    const r = powershell(`& { ${PS_UNPROTECT} } '${b64}'`);
    if (r.status !== 0) throw new Error(`[keychain] DPAPI decrypt failed (exit ${r.status}): ${r.stderr || r.stdout}`);
    const out = (r.stdout || '').trim();
    if (!out) throw new Error(`[keychain] DPAPI decrypt returned empty output (stderr: ${(r.stderr || '').trim()})`);
    return out;
  }

  async function prewarmOnce() {
    if (ttlMs === 0) return;
    const dir = secretsDir();
    const entries = await fs.promises.readdir(dir, { withFileTypes: true });
    const epoch = cache.getEpoch();
    const rows = [];
    for (const entry of entries) {
      if (!entry.isFile() || !entry.name.endsWith('.dpapi')) continue;
      const account = entry.name.slice(0, -'.dpapi'.length);
      try {
        const b64 = (await fs.promises.readFile(path.join(dir, entry.name), 'utf8')).trim();
        // Account names are filenames (no '|' on Windows) and ciphertexts
        // are base64 — the line protocol below stays unambiguous.
        if (b64) rows.push({ account, generation: cache.generationOf(account), b64 });
      } catch {
        // Individual corrupt or deleted entries must not prevent the
        // remaining secrets from warming.
      }
    }
    if (rows.length === 0) return;
    const r = await powershellAsync(
      PS_UNPROTECT_BATCH,
      `${rows.map((row) => `${row.account}|${row.b64}`).join('\n')}\n`
    );
    if (r.error || r.status !== 0) return;
    const generations = new Map(rows.map((row) => [row.account, row.generation]));
    for (const line of String(r.stdout || '').split(/\r?\n/)) {
      const separator = line.indexOf('|');
      if (separator <= 0) continue;
      const account = line.slice(0, separator);
      if (!generations.has(account)) continue;
      try {
        const value = Buffer.from(line.slice(separator + 1), 'base64').toString('utf8');
        if (!value) continue;
        if (cache.getEpoch() !== epoch || cache.generationOf(account) !== generations.get(account)) continue;
        cache.set(account, value);
      } catch {
        // An undecodable row must not prevent the remaining secrets from warming.
      }
    }
  }

  function set(account, value) {
    dpapiExists.clear();
    const dir = secretsDir();
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    // The secret travels via stdin (base64 of UTF-8) so it never appears in the
    // process argv or needs script-level quoting.
    const r = powershell(`& { ${PS_PROTECT} }`, Buffer.from(value, 'utf8').toString('base64'));
    if (r.status !== 0) throw new Error(`[keychain] DPAPI encrypt failed (exit ${r.status}): ${r.stderr || r.stdout}`);
    const out = (r.stdout || '').trim();
    if (!out) throw new Error(`[keychain] DPAPI encrypt returned empty output (stderr: ${(r.stderr || '').trim()})`);
    writeOwnerOnlyAtomicSync(dpApiFile(account), out);
  }

  function remove(account) {
    dpapiExists.clear();
    try {
      fs.unlinkSync(dpApiFile(account));
    } catch (error) {
      if (error?.code !== 'ENOENT') throw error;
    }
  }

  return {
    get,
    set,
    delete: remove,
    prewarmOnce,
    dpApiFileExists,
    hasCachedAbsence,
    noteAbsence: (account) => noteExists(account, false),
    deleteExistsCache,
  };
}

module.exports = { createWin32Backend };
