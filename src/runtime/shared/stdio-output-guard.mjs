// Stdio output guard for Node protocol entrypoints (JSON-RPC / MCP / framed IPC).
// Redirects stray non-protocol `console.*` and `process.stdout.write` calls to stderr
// while routing protocol frames through the captured raw stdout stream via a bounded,
// FIFO-serialized queue with backpressure (`drain`) and transient `ENOBUFS`/`EAGAIN` retry.

import { Console } from 'node:console';

// WHY: bounds queued protocol frames under slow-consumer backpressure.
export const DEFAULT_MAX_PENDING_FRAMES = 256;

// WHY: bounds queued bytes on protocol stdout to fail closed before unbounded memory growth.
export const DEFAULT_MAX_PENDING_BYTES = 8 * 1024 * 1024;

// WHY: bounds ENOBUFS/EAGAIN retry attempts so permanently wedged pipes fail closed.
export const DEFAULT_MAX_TRANSIENT_RETRIES = 16;

// WHY: short initial backoff for transient pipe/socket buffer pressure.
export const DEFAULT_RETRY_BASE_DELAY_MS = 5;

// WHY: caps per-retry backoff while draining transient kernel buffer pressure.
export const DEFAULT_RETRY_MAX_DELAY_MS = 100;

const TRANSIENT_ERROR_CODES = new Set(['ENOBUFS', 'EAGAIN', 'EWOULDBLOCK']);
const STDOUT_CONSOLE_METHODS = ['log', 'info', 'debug', 'dir', 'table'];

export class StdioOutputQueueOverflowError extends Error {
  constructor(message) {
    super(message);
    this.name = 'StdioOutputQueueOverflowError';
    this.code = 'ERR_STDIO_QUEUE_OVERFLOW';
  }
}

function defaultSleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function isTransientWriteError(error) {
  return Boolean(error && typeof error === 'object' && TRANSIENT_ERROR_CODES.has(error.code));
}

function toBuffer(data) {
  if (Buffer.isBuffer(data)) return data;
  if (typeof data === 'string') return Buffer.from(data, 'utf8');
  if (data instanceof Uint8Array) return Buffer.from(data.buffer, data.byteOffset, data.byteLength);
  throw new TypeError('writeFrame expects a string, Buffer, or Uint8Array');
}

function attemptRawWrite(stdout, rawStdoutWrite, buffer) {
  return new Promise((resolve, reject) => {
    let settled = false;
    let callbackDone = false;
    let needsDrain = false;
    let drained = false;

    const cleanup = () => {
      if (typeof stdout.off === 'function') {
        stdout.off('drain', onDrain);
        stdout.off('error', onError);
        stdout.off('close', onClose);
      } else if (typeof stdout.removeListener === 'function') {
        stdout.removeListener('drain', onDrain);
        stdout.removeListener('error', onError);
        stdout.removeListener('close', onClose);
      }
    };

    const finishOk = () => {
      if (settled) return;
      if (!callbackDone || (needsDrain && !drained)) return;
      settled = true;
      cleanup();
      resolve();
    };

    const finishErr = (error) => {
      if (settled) return;
      settled = true;
      cleanup();
      reject(error);
    };

    const onDrain = () => {
      drained = true;
      finishOk();
    };

    const onError = (error) => {
      finishErr(error);
    };

    const onClose = () => {
      if (!settled) {
        const err = new Error('protocol stdout stream closed before frame completed');
        err.code = 'EPIPE';
        finishErr(err);
      }
    };

    const onCallback = (error) => {
      if (error) {
        finishErr(error);
        return;
      }
      callbackDone = true;
      finishOk();
    };

    if (typeof stdout.on === 'function') {
      stdout.on('drain', onDrain);
      stdout.on('error', onError);
      stdout.on('close', onClose);
    }

    try {
      const ok = rawStdoutWrite(buffer, onCallback);
      if (ok === false) {
        needsDrain = true;
      } else {
        drained = true;
      }
      // Some minimal mock streams do not invoke the callback synchronously or at all if arity < 2.
      if (rawStdoutWrite.length === 1) {
        callbackDone = true;
      }
      finishOk();
    } catch (error) {
      finishErr(error);
    }
  });
}

/**
 * Installs a stdio output guard that redirects non-protocol `console.*` and `stdout.write`
 * calls to `stderr` while returning a serialized, bounded protocol writer bound to the raw `stdout`.
 */
export function installStdioOutputGuard({
  stdout = process.stdout,
  stderr = process.stderr,
  consoleTarget = globalThis.console,
  maxPendingFrames = DEFAULT_MAX_PENDING_FRAMES,
  maxPendingBytes = DEFAULT_MAX_PENDING_BYTES,
  maxTransientRetries = DEFAULT_MAX_TRANSIENT_RETRIES,
  retryBaseDelayMs = DEFAULT_RETRY_BASE_DELAY_MS,
  retryMaxDelayMs = DEFAULT_RETRY_MAX_DELAY_MS,
  sleep = defaultSleep,
} = {}) {
  if (!stdout || typeof stdout.write !== 'function') {
    throw new TypeError('installStdioOutputGuard requires a writable stdout stream');
  }
  if (!stderr || typeof stderr.write !== 'function') {
    throw new TypeError('installStdioOutputGuard requires a writable stderr stream');
  }
  if (!Number.isInteger(maxPendingFrames) || maxPendingFrames < 1) {
    throw new RangeError('maxPendingFrames must be a positive integer');
  }
  if (!Number.isInteger(maxPendingBytes) || maxPendingBytes < 1) {
    throw new RangeError('maxPendingBytes must be a positive integer');
  }
  if (!Number.isInteger(maxTransientRetries) || maxTransientRetries < 0) {
    throw new RangeError('maxTransientRetries must be a non-negative integer');
  }

  const rawStdoutWrite = stdout.write.bind(stdout);
  const rawStderrWrite = stderr.write.bind(stderr);
  const hasOwnStdoutWrite = Object.prototype.hasOwnProperty.call(stdout, 'write');
  const originalStdoutWrite = stdout.write;

  const stderrConsole = new Console({ stdout: stderr, stderr });
  const savedConsoleMethods = new Map();
  if (consoleTarget) {
    for (const method of STDOUT_CONSOLE_METHODS) {
      if (typeof consoleTarget[method] === 'function') {
        savedConsoleMethods.set(method, {
          own: Object.prototype.hasOwnProperty.call(consoleTarget, method),
          value: consoleTarget[method],
        });
        consoleTarget[method] = stderrConsole[method].bind(stderrConsole);
      }
    }
  }

  // Redirect all non-protocol stdout.write calls to stderr (best-effort, never throws).
  stdout.write = function guardedStdoutWrite(chunk, encoding, callback) {
    let cb = callback;
    let enc = encoding;
    if (typeof enc === 'function') {
      cb = enc;
      enc = undefined;
    }
    try {
      if (enc !== undefined) {
        return rawStderrWrite(chunk, enc, cb);
      }
      return rawStderrWrite(chunk, cb);
    } catch {
      if (typeof cb === 'function') {
        queueMicrotask(() => cb());
      }
      return false;
    }
  };

  const queue = [];
  let pendingBytes = 0;
  let pumping = false;
  let restored = false;
  let drainResolvers = [];

  function notifyIdleIfEmpty() {
    if (!pumping && queue.length === 0 && drainResolvers.length > 0) {
      const resolvers = drainResolvers;
      drainResolvers = [];
      for (const resolve of resolvers) resolve();
    }
  }

  async function writeWithRetry(buffer) {
    for (let attempt = 0; ; attempt += 1) {
      try {
        await attemptRawWrite(stdout, rawStdoutWrite, buffer);
        return;
      } catch (error) {
        if (!isTransientWriteError(error) || attempt >= maxTransientRetries) {
          throw error;
        }
        const delay = Math.min(retryMaxDelayMs, retryBaseDelayMs * 2 ** attempt);
        await sleep(delay);
      }
    }
  }

  async function pump() {
    if (pumping) return;
    pumping = true;
    try {
      while (queue.length > 0) {
        const entry = queue.shift();
        try {
          await writeWithRetry(entry.buffer);
          pendingBytes -= entry.buffer.byteLength;
          entry.resolve();
        } catch (error) {
          pendingBytes -= entry.buffer.byteLength;
          entry.reject(error);
        }
      }
    } finally {
      pumping = false;
      notifyIdleIfEmpty();
    }
  }

  function writeFrame(data) {
    const buffer = toBuffer(data);
    const inFlightFrames = queue.length + (pumping ? 1 : 0);
    if (inFlightFrames >= maxPendingFrames) {
      return Promise.reject(
        new StdioOutputQueueOverflowError(
          `protocol stdout queue exceeded maxPendingFrames (${maxPendingFrames})`
        )
      );
    }
    if (pendingBytes + buffer.byteLength > maxPendingBytes) {
      return Promise.reject(
        new StdioOutputQueueOverflowError(
          `protocol stdout queue exceeded maxPendingBytes (${maxPendingBytes})`
        )
      );
    }
    pendingBytes += buffer.byteLength;
    return new Promise((resolve, reject) => {
      queue.push({ buffer, resolve, reject });
      void pump();
    });
  }

  function flush() {
    if (!pumping && queue.length === 0) {
      return Promise.resolve();
    }
    return new Promise((resolve) => {
      drainResolvers.push(resolve);
    });
  }

  function stats() {
    return {
      pendingFrames: queue.length + (pumping ? 1 : 0),
      pendingBytes,
      restored,
    };
  }

  function restore() {
    if (restored) return;
    restored = true;
    if (hasOwnStdoutWrite) {
      stdout.write = originalStdoutWrite;
    } else {
      delete stdout.write;
    }
    if (consoleTarget) {
      for (const [method, saved] of savedConsoleMethods) {
        if (saved.own) {
          consoleTarget[method] = saved.value;
        } else {
          delete consoleTarget[method];
        }
      }
    }
  }

  return { writeFrame, flush, stats, restore };
}
