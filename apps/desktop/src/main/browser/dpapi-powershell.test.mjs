import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import test from 'node:test';

import { createPowerShellDpapi, DPAPI_BATCH_SIZE, DPAPI_MAX_STDIO_BYTES } from './dpapi-powershell.ts';

/** A launcher whose child answers from `respond(stdinText)`; `launches` records every call. */
function fakeLauncher(respond) {
  const launches = [];
  const spawnProcess = (command, args, options) => {
    const child = new EventEmitter();
    child.stdin = new PassThrough();
    child.stdout = new PassThrough();
    child.stderr = new PassThrough();
    child.killed = false;
    child.kill = () => {
      child.killed = true;
    };
    const chunks = [];
    child.stdin.on('data', (chunk) => chunks.push(chunk));
    child.stdin.on('end', () => {
      const text = Buffer.concat(chunks).toString('ascii');
      launches.push({ command, args, options, stdin: text, child });
      respond(text, child);
    });
    return child;
  };
  return { spawnProcess, launches };
}

const answer = (child, text, code = 0) => {
  child.stdout.write(text);
  child.emit('close', code);
};

test('blobs travel on stdin, never in the arguments, and plaintexts come back in order', async () => {
  const { spawnProcess, launches } = fakeLauncher((text, child) => {
    const lines = text.trimEnd().split('\n');
    // Stand-in unwrap: reverse the bytes of the second blob, refuse the first.
    answer(child, `\n${Buffer.from([3, 2, 1]).toString('base64')}\n`);
    assert.equal(lines.length, 2);
  });
  const unprotect = createPowerShellDpapi({ spawnProcess, systemRoot: 'C:\\Windows' });
  const secretBlob = Buffer.from([1, 2, 3, 250, 251]);
  const result = await unprotect([secretBlob, Buffer.from([9, 9])]);
  assert.equal(result[0], undefined);
  assert.deepEqual([...result[1]], [3, 2, 1]);
  const [launch] = launches;
  assert.match(launch.command, /WindowsPowerShell[\\/]v1\.0[\\/]powershell\.exe$/);
  assert.deepEqual(launch.args.slice(0, 3), ['-NoProfile', '-NonInteractive', '-EncodedCommand']);
  assert.equal(launch.options.windowsHide, true);
  assert.ok(!JSON.stringify(launch.args).includes(secretBlob.toString('base64')), 'the blob is not an argument');
  assert.ok(launch.stdin.includes(secretBlob.toString('base64')), 'the blob is on stdin');
  const script = Buffer.from(launch.args[3], 'base64').toString('utf16le');
  assert.match(script, /ProtectedData\]::Unprotect/);
  assert.match(script, /DataProtectionScope\]::CurrentUser/);
});

test('a long list is split into batches of the batch size', async () => {
  const sizes = [];
  const { spawnProcess } = fakeLauncher((text, child) => {
    const count = text.trimEnd().split('\n').length;
    sizes.push(count);
    answer(child, `${Buffer.from([7]).toString('base64')}\n`.repeat(count));
  });
  const unprotect = createPowerShellDpapi({ spawnProcess });
  const blobs = Array.from({ length: DPAPI_BATCH_SIZE * 2 + 3 }, () => Buffer.from([1]));
  const result = await unprotect(blobs);
  assert.deepEqual(sizes, [DPAPI_BATCH_SIZE, DPAPI_BATCH_SIZE, 3]);
  assert.equal(result.length, blobs.length);
  assert.ok(result.every((entry) => entry?.[0] === 7));
});

test('an empty list launches nothing', async () => {
  const { spawnProcess, launches } = fakeLauncher(() => assert.fail('launched'));
  assert.deepEqual(await createPowerShellDpapi({ spawnProcess })([]), []);
  assert.equal(launches.length, 0);
});

test('a non-zero exit fails and says nothing the child printed', async () => {
  const { spawnProcess } = fakeLauncher((_text, child) => {
    child.stderr.write('secret-looking stderr');
    answer(child, 'AAAA\n', 1);
  });
  await assert.rejects(createPowerShellDpapi({ spawnProcess })([Buffer.from([1])]), (error) => {
    assert.match(error.message, /exit 1/);
    assert.doesNotMatch(error.message, /secret-looking|AAAA/);
    return true;
  });
});

test('an answer with the wrong number of lines is refused', async () => {
  const { spawnProcess } = fakeLauncher((_text, child) => answer(child, `${Buffer.from([1]).toString('base64')}\n`));
  await assert.rejects(
    createPowerShellDpapi({ spawnProcess })([Buffer.from([1]), Buffer.from([2])]),
    /unexpected result/
  );
});

test('a child that never answers is killed at the timeout', async () => {
  let launched;
  const { spawnProcess } = fakeLauncher((_text, child) => {
    launched = child;
  });
  await assert.rejects(createPowerShellDpapi({ spawnProcess, timeoutMs: 20 })([Buffer.from([1])]), /timed out/);
  assert.equal(launched.killed, true);
});

test('output over the cap kills the child and fails', async () => {
  let launched;
  const { spawnProcess } = fakeLauncher((_text, child) => {
    launched = child;
    child.stdout.write(Buffer.alloc(DPAPI_MAX_STDIO_BYTES + 1, 0x41));
  });
  await assert.rejects(createPowerShellDpapi({ spawnProcess })([Buffer.from([1])]), /too much data/);
  assert.equal(launched.killed, true);
});

test('a launch error is reported', async () => {
  const spawnProcess = () => {
    const child = new EventEmitter();
    child.stdin = new PassThrough();
    child.stdout = new PassThrough();
    child.stderr = new PassThrough();
    child.kill = () => {};
    queueMicrotask(() => child.emit('error', new Error('spawn powershell.exe ENOENT')));
    return child;
  };
  await assert.rejects(createPowerShellDpapi({ spawnProcess })([Buffer.from([1])]), /ENOENT/);
});

test('batches share one total time budget on top of the per-batch timeout', async () => {
  const sizes = [];
  const { spawnProcess } = fakeLauncher((text, child) => {
    const count = text.trimEnd().split('\n').length;
    sizes.push(count);
    setTimeout(() => answer(child, `${Buffer.from([7]).toString('base64')}\n`.repeat(count)), 40);
  });
  const unprotect = createPowerShellDpapi({ spawnProcess, timeoutMs: 1_000, totalTimeoutMs: 60 });
  const blobs = Array.from({ length: DPAPI_BATCH_SIZE * 3 }, () => Buffer.from([1]));
  await assert.rejects(unprotect(blobs), /timed out/);
  assert.ok(sizes.length < 3, 'the budget ran out before the last batch started');
});

test('the per-batch timeout is cut to what the total budget has left', async () => {
  let launched;
  const { spawnProcess } = fakeLauncher((_text, child) => {
    launched = child;
  });
  const started = Date.now();
  await assert.rejects(
    createPowerShellDpapi({ spawnProcess, timeoutMs: 10_000, totalTimeoutMs: 30 })([Buffer.from([1])]),
    /timed out/
  );
  assert.ok(Date.now() - started < 2_000);
  assert.equal(launched.killed, true);
});
