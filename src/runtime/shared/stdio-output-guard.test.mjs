import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { PassThrough, Writable } from 'node:stream';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  StdioOutputQueueOverflowError,
  installStdioOutputGuard,
} from './stdio-output-guard.mjs';

class FakeWritable extends EventEmitter {
  constructor({ onWrite } = {}) {
    super();
    this.chunks = [];
    this.onWrite = onWrite ?? null;
  }

  write(chunk, encoding, callback) {
    let cb = callback;
    let enc = encoding;
    if (typeof enc === 'function') {
      cb = enc;
      enc = undefined;
    }
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk), enc || 'utf8');
    if (this.onWrite) {
      return this.onWrite(buf, cb, this);
    }
    this.chunks.push(buf);
    if (typeof cb === 'function') cb();
    return true;
  }

  text() {
    return Buffer.concat(this.chunks).toString('utf8');
  }
}

describe('stdio-output-guard', () => {
  it('redirects non-protocol console and stdout.write calls to stderr while keeping protocol frames on raw stdout', async () => {
    const stdout = new FakeWritable();
    const stderr = new FakeWritable();
    const origLog = () => {};
    const origInfo = () => {};
    const consoleTarget = { log: origLog, info: origInfo, debug: () => {}, dir: () => {}, table: () => {} };

    const guard = installStdioOutputGuard({ stdout, stderr, consoleTarget });
    try {
      consoleTarget.log('stray log %d', 1);
      consoleTarget.info('stray info');
      stdout.write('stray raw stdout\n');
      await guard.writeFrame('{"jsonrpc":"2.0","id":1}\n');
      await guard.flush();

      assert.equal(stdout.text(), '{"jsonrpc":"2.0","id":1}\n');
      assert.match(stderr.text(), /stray log 1/);
      assert.match(stderr.text(), /stray info/);
      assert.match(stderr.text(), /stray raw stdout/);
    } finally {
      guard.restore();
    }

    assert.equal(consoleTarget.log, origLog);
    assert.equal(consoleTarget.info, origInfo);
    stdout.write('after restore\n');
    assert.match(stdout.text(), /after restore/);
  });

  it('serializes frames in strict FIFO order across backpressure drain events', async () => {
    const order = [];
    let releaseFirstDrain = null;
    const stdout = new FakeWritable({
      onWrite(buf, cb, stream) {
        const label = buf.toString('utf8').trim();
        order.push(`write:${label}`);
        stream.chunks.push(buf);
        if (typeof cb === 'function') cb();
        if (label === 'frame-1') {
          releaseFirstDrain = () => stream.emit('drain');
          return false;
        }
        return true;
      },
    });
    const stderr = new FakeWritable();
    const guard = installStdioOutputGuard({ stdout, stderr, consoleTarget: null });

    const p1 = guard.writeFrame('frame-1\n');
    const p2 = guard.writeFrame('frame-2\n');
    const p3 = guard.writeFrame('frame-3\n');

    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.deepEqual(order, ['write:frame-1']);
    assert.ok(releaseFirstDrain, 'first frame should wait on drain');
    releaseFirstDrain();

    await Promise.all([p1, p2, p3]);
    assert.deepEqual(order, ['write:frame-1', 'write:frame-2', 'write:frame-3']);
    assert.equal(stdout.text(), 'frame-1\nframe-2\nframe-3\n');
    guard.restore();
  });

  it('retries transient ENOBUFS and EAGAIN errors with bounded backoff and succeeds once cleared', async () => {
    let calls = 0;
    const delays = [];
    const stdout = new FakeWritable({
      onWrite(buf, cb, stream) {
        calls += 1;
        if (calls === 1) {
          const err = new Error('no buffer space');
          err.code = 'ENOBUFS';
          throw err;
        }
        if (calls === 2) {
          const err = new Error('resource temporarily unavailable');
          err.code = 'EAGAIN';
          if (typeof cb === 'function') cb(err);
          return false;
        }
        stream.chunks.push(buf);
        if (typeof cb === 'function') cb();
        return true;
      },
    });
    const stderr = new FakeWritable();
    const guard = installStdioOutputGuard({
      stdout,
      stderr,
      consoleTarget: null,
      retryBaseDelayMs: 5,
      retryMaxDelayMs: 50,
      sleep: async (ms) => {
        delays.push(ms);
      },
    });

    await guard.writeFrame('recovered\n');
    assert.equal(calls, 3);
    assert.deepEqual(delays, [5, 10]);
    assert.equal(stdout.text(), 'recovered\n');
    guard.restore();
  });

  it('fails closed when transient retries are exhausted or queue bounds are exceeded', async () => {
    const persistentStdout = new FakeWritable({
      onWrite() {
        const err = new Error('buffer permanently full');
        err.code = 'ENOBUFS';
        throw err;
      },
    });
    const stderr = new FakeWritable();
    const retryGuard = installStdioOutputGuard({
      stdout: persistentStdout,
      stderr,
      consoleTarget: null,
      maxTransientRetries: 2,
      sleep: async () => {},
    });
    await assert.rejects(() => retryGuard.writeFrame('fail\n'), { code: 'ENOBUFS' });
    retryGuard.restore();

    // Queue frame limit overflow.
    const blockedStdout = new FakeWritable({
      onWrite(buf, cb, stream) {
        stream.chunks.push(buf);
        if (typeof cb === 'function') cb();
        return false; // Hold waiting on drain.
      },
    });
    const boundedGuard = installStdioOutputGuard({
      stdout: blockedStdout,
      stderr,
      consoleTarget: null,
      maxPendingFrames: 2,
      maxPendingBytes: 1024,
    });
    const first = boundedGuard.writeFrame('a');
    const second = boundedGuard.writeFrame('b');
    await assert.rejects(
      () => boundedGuard.writeFrame('c'),
      (error) => error instanceof StdioOutputQueueOverflowError && error.code === 'ERR_STDIO_QUEUE_OVERFLOW'
    );
    blockedStdout.emit('drain');
    await first;
    blockedStdout.emit('drain');
    await second;
    boundedGuard.restore();

    // Queue byte limit overflow.
    const byteGuard = installStdioOutputGuard({
      stdout: new FakeWritable(),
      stderr,
      consoleTarget: null,
      maxPendingFrames: 10,
      maxPendingBytes: 8,
    });
    await assert.rejects(
      () => byteGuard.writeFrame('0123456789'),
      (error) => error instanceof StdioOutputQueueOverflowError && error.code === 'ERR_STDIO_QUEUE_OVERFLOW'
    );
    byteGuard.restore();
  });

  it('keeps pptx-script-entry stdout clean with only the framed answer even when stray console/stdout writes occur', () => {
    const entryPath = fileURLToPath(new URL('../office/authoring/pptx-script-entry.mjs', import.meta.url));
    const scratch = mkdtempSync(join(tmpdir(), 'easyhub-output-guard-'));
    try {
      const result = spawnSync(process.execPath, [entryPath], {
        input: JSON.stringify({
          script: `
            globalThis.console.log('LEAKED_CONSOLE_LOG');
            globalThis.process.stdout.write('LEAKED_RAW_STDOUT\\n');
            throw new Error('intentional-abort');
          `,
          output: join(scratch, 'out.pptx'),
        }),
        encoding: 'utf8',
        timeout: 15_000,
      });
      assert.equal(result.status, 0, `stderr: ${result.stderr}`);
      const marker = '\u0000easyhub-pptx-script-answer\u0000';
      assert.ok(result.stdout.startsWith(marker), `stdout was polluted: ${JSON.stringify(result.stdout)}`);
      const stdoutLines = result.stdout.trimEnd().split('\n');
      assert.equal(stdoutLines.length, 1, `expected single framed line on stdout, got: ${JSON.stringify(result.stdout)}`);
      assert.match(result.stderr, /LEAKED_CONSOLE_LOG/);
      assert.match(result.stderr, /LEAKED_RAW_STDOUT/);
      const payload = JSON.parse(stdoutLines[0].slice(marker.length));
      assert.equal(payload.ok, false);
      assert.match(payload.error.message, /intentional-abort/);
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  });

  it('handles real Node Writable callback errors and ended streams without unhandled error crashes', async () => {
    const failing = new Writable({
      autoDestroy: false,
      write(_chunk, _enc, cb) {
        const err = new Error('transient');
        err.code = 'ENOBUFS';
        cb(err);
      },
    });
    const stderr = new PassThrough();
    const guard = installStdioOutputGuard({
      stdout: failing,
      stderr,
      consoleTarget: null,
      maxTransientRetries: 1,
      sleep: async () => {},
    });
    await assert.rejects(() => guard.writeFrame('hello\n'), { code: 'ENOBUFS' });
    guard.restore();
    await new Promise((resolve) => setTimeout(resolve, 20));

    const ended = new PassThrough();
    ended.end();
    await new Promise((resolve) => setTimeout(resolve, 10));
    const endedGuard = installStdioOutputGuard({ stdout: ended, stderr, consoleTarget: null });
    await assert.rejects(() => endedGuard.writeFrame('after-end\n'), { code: 'ERR_STREAM_WRITE_AFTER_END' });
    endedGuard.restore();
    await new Promise((resolve) => setTimeout(resolve, 20));
  });

  it('fails closed on drain timeout and defensively copies queued caller buffers', async () => {
    const wedged = new FakeWritable({
      onWrite(_buf, cb) {
        if (typeof cb === 'function') cb();
        return false; // Never emits drain.
      },
    });
    const stderr = new FakeWritable();
    const timeoutGuard = installStdioOutputGuard({
      stdout: wedged,
      stderr,
      consoleTarget: null,
      drainTimeoutMs: 25,
    });
    await assert.rejects(() => timeoutGuard.writeFrame('stuck\n'), { code: 'ETIMEDOUT' });
    await timeoutGuard.flush();
    timeoutGuard.restore();

    let releaseDrain = null;
    const stdout = new FakeWritable({
      onWrite(buf, cb, stream) {
        stream.chunks.push(buf);
        if (typeof cb === 'function') cb();
        if (stream.chunks.length === 1) {
          releaseDrain = () => stream.emit('drain');
          return false;
        }
        return true;
      },
    });
    const copyGuard = installStdioOutputGuard({ stdout, stderr, consoleTarget: null });
    const first = copyGuard.writeFrame('first\n');
    const mutable = Buffer.from('original\n');
    const second = copyGuard.writeFrame(mutable);
    mutable.fill('X');
    releaseDrain();
    await Promise.all([first, second]);
    assert.equal(stdout.text(), 'first\noriginal\n');
    copyGuard.restore();
  });
});
