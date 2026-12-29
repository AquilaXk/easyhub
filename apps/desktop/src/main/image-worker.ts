import { type ChildProcess, spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';

export const DEFAULT_IMAGE_WORKER_QUEUE_LIMIT = 64;
export const DEFAULT_IMAGE_WORKER_TIMEOUT_MS = 30_000;
export const DEFAULT_IMAGE_WORKER_MAX_CONSECUTIVE_CRASHES = 4;

export interface ImageWorkerRequest {
  readonly op: string;
  readonly payload: unknown;
}

export interface ImageWorkerResponseMessage {
  readonly id: number;
  readonly ok: boolean;
  readonly result?: unknown;
  readonly error?: string;
}

export interface ImageWorkerWireRequest {
  readonly id: number;
  readonly op: string;
  readonly payload: unknown;
}

/** Minimal handle for a persistent worker process (Node ChildProcess or test fake). */
export interface PersistentWorkerHandle {
  send(message: ImageWorkerWireRequest): boolean;
  kill(): void;
  on(event: 'message', listener: (message: ImageWorkerResponseMessage) => void): unknown;
  on(event: 'exit', listener: (code: number | null, signal: NodeJS.Signals | null) => void): unknown;
  on(event: 'error', listener: (error: Error) => void): unknown;
}

export interface PersistentImageWorkerOptions {
  readonly maxQueueSize?: number;
  readonly requestTimeoutMs?: number;
  readonly maxConsecutiveCrashes?: number;
  readonly spawnWorker?: () => PersistentWorkerHandle;
  readonly onWorkerEvent?: (event: string, details?: Record<string, unknown>) => void;
}

interface QueuedTask {
  readonly id: number;
  readonly request: ImageWorkerRequest;
  readonly timeoutMs: number;
  readonly resolve: (value: unknown) => void;
  readonly reject: (error: Error) => void;
}

// Inline persistent worker loop run under ELECTRON_RUN_AS_NODE=1 so all image transforms stay in one
// long-lived process instead of spawning a new thread/process per call (avoiding Windows TLS-slot exhaustion).
const PERSISTENT_WORKER_BOOTSTRAP = `
const { createInterface } = require('node:readline');
const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
function reply(msg) {
  process.stdout.write(JSON.stringify(msg) + '\\n');
}
rl.on('line', async (line) => {
  if (!line.trim()) return;
  let req;
  try {
    req = JSON.parse(line);
  } catch {
    return;
  }
  const id = req.id;
  try {
    if (req.op === 'ping') {
      reply({ id, ok: true, result: { pid: process.pid } });
      return;
    }
    if (req.op === 'echo') {
      reply({ id, ok: true, result: req.payload });
      return;
    }
    if (req.op === 'sharp') {
      const sharp = require('sharp');
      const input = Buffer.from(req.payload.inputBase64, 'base64');
      let pipeline = sharp(input);
      if (req.payload.resize) pipeline = pipeline.resize(req.payload.resize);
      if (req.payload.format === 'jpeg') pipeline = pipeline.jpeg(req.payload.formatOptions || {});
      else if (req.payload.format === 'png') pipeline = pipeline.png(req.payload.formatOptions || {});
      else if (req.payload.format === 'webp') pipeline = pipeline.webp(req.payload.formatOptions || {});
      const out = await pipeline.toBuffer({ resolveWithObject: true });
      reply({
        id,
        ok: true,
        result: {
          dataBase64: out.data.toString('base64'),
          width: out.info.width,
          height: out.info.height,
          format: out.info.format,
          size: out.info.size,
        },
      });
      return;
    }
    reply({ id, ok: false, error: 'Unsupported image worker operation: ' + String(req.op) });
  } catch (error) {
    reply({ id, ok: false, error: error instanceof Error ? error.message : String(error) });
  }
});
`;

/** Spawns a persistent Node child process communicating over newline-delimited JSON stdio. */
export function spawnDefaultImageWorker(): PersistentWorkerHandle {
  const emitter = new EventEmitter();
  const child: ChildProcess = spawn(process.execPath, ['-e', PERSISTENT_WORKER_BOOTSTRAP], {
    stdio: ['pipe', 'pipe', 'ignore'],
    windowsHide: true,
    env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' },
  });

  let stdoutBuffer = '';
  child.stdout?.setEncoding('utf8');
  child.stdout?.on('data', (chunk: string) => {
    stdoutBuffer += chunk;
    for (;;) {
      const nl = stdoutBuffer.indexOf('\n');
      if (nl === -1) break;
      const line = stdoutBuffer.slice(0, nl).trim();
      stdoutBuffer = stdoutBuffer.slice(nl + 1);
      if (!line) continue;
      try {
        emitter.emit('message', JSON.parse(line) as ImageWorkerResponseMessage);
      } catch {
        // Ignore malformed noise from native libs writing to stdout.
      }
    }
  });
  child.once('exit', (code, signal) => emitter.emit('exit', code, signal));
  child.once('error', (error) => emitter.emit('error', error));
  child.unref?.();

  return {
    send(message) {
      if (!child.stdin || child.stdin.destroyed || child.killed) return false;
      try {
        child.stdin.write(`${JSON.stringify(message)}\n`);
        return true;
      } catch {
        return false;
      }
    },
    kill() {
      try {
        child.stdin?.end();
      } catch {
        /* already closed */
      }
      try {
        child.kill();
      } catch {
        /* already exited */
      }
    },
    on(event: string, listener: (...args: unknown[]) => void) {
      emitter.on(event, listener);
    },
  } as PersistentWorkerHandle;
}

/**
 * Single long-lived persistent image worker with bounded FIFO queue, per-request timeout,
 * automatic crash recovery, and clean disposal on app quit.
 */
export class PersistentImageWorker {
  private readonly maxQueueSize: number;
  private readonly requestTimeoutMs: number;
  private readonly maxConsecutiveCrashes: number;
  private readonly spawnWorker: () => PersistentWorkerHandle;
  private readonly onWorkerEvent?: (event: string, details?: Record<string, unknown>) => void;

  private worker: PersistentWorkerHandle | null = null;
  private readonly queue: QueuedTask[] = [];
  private activeTask: QueuedTask | null = null;
  private activeTimer: ReturnType<typeof setTimeout> | null = null;
  private nextRequestId = 1;
  private consecutiveCrashes = 0;
  private spawnCount = 0;
  private disposed = false;

  constructor(options: PersistentImageWorkerOptions = {}) {
    this.maxQueueSize = Math.max(1, options.maxQueueSize ?? DEFAULT_IMAGE_WORKER_QUEUE_LIMIT);
    this.requestTimeoutMs = Math.max(10, options.requestTimeoutMs ?? DEFAULT_IMAGE_WORKER_TIMEOUT_MS);
    this.maxConsecutiveCrashes = Math.max(
      1,
      options.maxConsecutiveCrashes ?? DEFAULT_IMAGE_WORKER_MAX_CONSECUTIVE_CRASHES
    );
    this.spawnWorker = options.spawnWorker ?? spawnDefaultImageWorker;
    this.onWorkerEvent = options.onWorkerEvent;
  }

  get isDisposed(): boolean {
    return this.disposed;
  }

  get pendingCount(): number {
    return this.queue.length + (this.activeTask ? 1 : 0);
  }

  get totalSpawns(): number {
    return this.spawnCount;
  }

  execute<T = unknown>(request: ImageWorkerRequest, options?: { timeoutMs?: number }): Promise<T> {
    if (this.disposed) {
      return Promise.reject(new Error('Image worker has been disposed.'));
    }
    if (this.queue.length >= this.maxQueueSize) {
      return Promise.reject(new Error(`Image worker queue limit (${this.maxQueueSize}) exceeded.`));
    }

    return new Promise<T>((resolve, reject) => {
      const task: QueuedTask = {
        id: this.nextRequestId++,
        request,
        timeoutMs: Math.max(10, options?.timeoutMs ?? this.requestTimeoutMs),
        resolve: (value) => resolve(value as T),
        reject,
      };
      this.queue.push(task);
      this.pump();
    });
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.clearActiveTimer();
    const error = new Error('Image worker disposed.');
    if (this.activeTask) {
      const current = this.activeTask;
      this.activeTask = null;
      current.reject(error);
    }
    while (this.queue.length > 0) {
      this.queue.shift()?.reject(error);
    }
    this.terminateWorker();
  }

  private ensureWorker(): PersistentWorkerHandle | null {
    if (this.worker) return this.worker;
    if (this.disposed) return null;

    let handle: PersistentWorkerHandle;
    try {
      handle = this.spawnWorker();
    } catch (error) {
      this.handleWorkerFailure(error instanceof Error ? error : new Error(String(error)));
      return null;
    }

    this.spawnCount += 1;
    this.worker = handle;
    this.onWorkerEvent?.('spawn', { spawnCount: this.spawnCount });

    handle.on('message', (message) => {
      if (this.worker !== handle) return;
      this.handleMessage(message);
    });
    handle.on('exit', (code, signal) => {
      if (this.worker !== handle) return;
      this.worker = null;
      this.handleWorkerFailure(
        new Error(`Image worker exited unexpectedly (code=${code ?? 'null'}, signal=${signal ?? 'null'}).`)
      );
    });
    handle.on('error', (error) => {
      if (this.worker !== handle) return;
      this.worker = null;
      this.handleWorkerFailure(error);
    });

    return handle;
  }

  private pump(): void {
    if (this.disposed || this.activeTask || this.queue.length === 0) return;

    const handle = this.ensureWorker();
    if (!handle) return;

    const task = this.queue.shift();
    if (!task) return;
    this.activeTask = task;

    this.activeTimer = setTimeout(() => {
      if (this.activeTask !== task) return;
      this.activeTask = null;
      this.activeTimer = null;
      this.terminateWorker();
      this.onWorkerEvent?.('timeout', { id: task.id, op: task.request.op, timeoutMs: task.timeoutMs });
      task.reject(new Error(`Image worker request "${task.request.op}" timed out after ${task.timeoutMs}ms.`));
      this.pump();
    }, task.timeoutMs);
    this.activeTimer.unref?.();

    const sent = handle.send({
      id: task.id,
      op: task.request.op,
      payload: task.request.payload,
    });
    if (!sent) {
      this.clearActiveTimer();
      this.activeTask = null;
      this.terminateWorker();
      task.reject(new Error('Image worker transport closed before request could be sent.'));
      this.pump();
    }
  }

  private handleMessage(message: ImageWorkerResponseMessage): void {
    const task = this.activeTask;
    if (!task || message.id !== task.id) return;

    this.clearActiveTimer();
    this.activeTask = null;
    this.consecutiveCrashes = 0;

    if (message.ok) {
      task.resolve(message.result);
    } else {
      task.reject(new Error(message.error || 'Image worker operation failed.'));
    }
    this.pump();
  }

  private handleWorkerFailure(error: Error): void {
    if (this.disposed) return;
    this.clearActiveTimer();
    this.consecutiveCrashes += 1;
    this.onWorkerEvent?.('crash', { consecutiveCrashes: this.consecutiveCrashes, message: error.message });

    if (this.activeTask) {
      const failed = this.activeTask;
      this.activeTask = null;
      failed.reject(error);
    }

    if (this.consecutiveCrashes >= this.maxConsecutiveCrashes) {
      const breakerError = new Error(
        `Image worker crashed ${this.consecutiveCrashes} times consecutively: ${error.message}`
      );
      while (this.queue.length > 0) {
        this.queue.shift()?.reject(breakerError);
      }
      this.consecutiveCrashes = 0;
      return;
    }

    this.pump();
  }

  private clearActiveTimer(): void {
    if (this.activeTimer) {
      clearTimeout(this.activeTimer);
      this.activeTimer = null;
    }
  }

  private terminateWorker(): void {
    const current = this.worker;
    this.worker = null;
    if (!current) return;
    try {
      current.kill();
    } catch {
      /* already dead */
    }
  }
}

let sharedImageWorker: PersistentImageWorker | null = null;

/** Returns the app-wide persistent image worker singleton (lazily created on first use). */
export function getSharedImageWorker(): PersistentImageWorker {
  sharedImageWorker ??= new PersistentImageWorker();
  return sharedImageWorker;
}

/** Disposes the app-wide persistent image worker cleanly during shutdown. */
export function disposeSharedImageWorker(): void {
  if (!sharedImageWorker) return;
  sharedImageWorker.dispose();
  sharedImageWorker = null;
}
