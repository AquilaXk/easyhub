import { createConnection } from 'node:net';

export const DEFAULT_STALE_PID_PROBE_TIMEOUT_MS = 1_500;

export interface DiscoveryLike {
  readonly state: string;
  readonly pid: number | null;
  readonly rpcPort: number | null;
  readonly controlPort: number | null;
  readonly token: string | null;
}

export interface ControlProbeResult {
  readonly alive: boolean;
  readonly reason: 'control-ok' | 'pid-mismatch' | 'control-unauthorized' | 'control-refused' | 'control-unreachable';
}

export interface StalePidVerificationResult {
  readonly valid: boolean;
  readonly reason:
    | 'not-serving'
    | 'no-pid'
    | 'pid-dead'
    | 'control-verified'
    | 'pid-reused-control-failed'
    | 'pid-reused-mismatch'
    | 'rpc-verified'
    | 'pid-reused-rpc-unreachable'
    | 'cmdline-mismatch';
}

export interface VerifyServingCoreOptions {
  readonly timeoutMs?: number;
  readonly processRuns?: (pid: number) => boolean;
  readonly fetchImpl?: typeof fetch;
  readonly probeTcp?: (port: number, timeoutMs: number) => Promise<boolean>;
  readonly readCommandLine?: (pid: number) => Promise<string | null>;
}

/** Checks whether `pid` refers to a currently running OS process. */
export function isProcessAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException)?.code === 'EPERM';
  }
}

/** Probes the core control HTTP endpoint to confirm the listening process is a matching EasyHub core. */
export async function probeCoreControl(
  discovery: Pick<DiscoveryLike, 'controlPort' | 'token' | 'pid'>,
  options: { timeoutMs?: number; fetchImpl?: typeof fetch } = {}
): Promise<ControlProbeResult> {
  const { controlPort, token, pid } = discovery;
  if (!controlPort || !token) return { alive: false, reason: 'control-unreachable' };
  const timeoutMs = options.timeoutMs ?? DEFAULT_STALE_PID_PROBE_TIMEOUT_MS;
  const fetchImpl = options.fetchImpl ?? fetch;

  try {
    const response = await fetchImpl(`http://127.0.0.1:${controlPort}/mgmt/status`, {
      headers: { authorization: `Bearer ${token}` },
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (response.status === 401 || response.status === 403) {
      return { alive: false, reason: 'control-unauthorized' };
    }
    if (!response.ok) {
      return { alive: false, reason: 'control-refused' };
    }
    const body = (await response.json().catch(() => null)) as Record<string, unknown> | null;
    if (!body || typeof body !== 'object') {
      return { alive: false, reason: 'control-refused' };
    }
    if (Number.isInteger(body.pid) && pid !== null && body.pid !== pid) {
      return { alive: false, reason: 'pid-mismatch' };
    }
    return { alive: true, reason: 'control-ok' };
  } catch {
    return { alive: false, reason: 'control-unreachable' };
  }
}

/** Performs a fast loopback TCP connect check for fallback liveness when no control endpoint is published. */
export function probeTcpLoopback(port: number, timeoutMs = DEFAULT_STALE_PID_PROBE_TIMEOUT_MS): Promise<boolean> {
  if (!Number.isInteger(port) || port < 1 || port > 65535) return Promise.resolve(false);
  return new Promise((resolve) => {
    let settled = false;
    const finish = (ok: boolean): void => {
      if (settled) return;
      settled = true;
      socket.destroy();
      resolve(ok);
    };
    const socket = createConnection({ host: '127.0.0.1', port });
    socket.setTimeout(timeoutMs, () => finish(false));
    socket.once('connect', () => finish(true));
    socket.once('error', () => finish(false));
  });
}

function commandLineMatchesEasyHubCore(commandLine: string): boolean {
  const normalized = commandLine.toLowerCase();
  return normalized.includes('easyhubd') || normalized.includes('easyhub');
}

/**
 * Verifies that a discovery record claiming `state === 'serving'` actually belongs to a live EasyHub core
 * rather than a dead process or an unrelated process that reused the same PID.
 */
export async function verifyServingCoreDiscovery(
  discovery: DiscoveryLike,
  options: VerifyServingCoreOptions = {}
): Promise<StalePidVerificationResult> {
  if (discovery.state !== 'serving') return { valid: true, reason: 'not-serving' };
  if (discovery.pid === null || !Number.isInteger(discovery.pid)) return { valid: true, reason: 'no-pid' };

  const runs = options.processRuns ?? isProcessAlive;
  if (!runs(discovery.pid)) {
    return { valid: false, reason: 'pid-dead' };
  }

  const timeoutMs = options.timeoutMs ?? DEFAULT_STALE_PID_PROBE_TIMEOUT_MS;
  if (discovery.controlPort && discovery.token) {
    const probe = await probeCoreControl(discovery, {
      timeoutMs,
      fetchImpl: options.fetchImpl,
    });
    if (probe.alive) return { valid: true, reason: 'control-verified' };
    return {
      valid: false,
      reason: probe.reason === 'pid-mismatch' ? 'pid-reused-mismatch' : 'pid-reused-control-failed',
    };
  }

  if (options.readCommandLine) {
    const cmdline = await options.readCommandLine(discovery.pid).catch(() => null);
    if (cmdline !== null && !commandLineMatchesEasyHubCore(cmdline)) {
      return { valid: false, reason: 'cmdline-mismatch' };
    }
  }

  if (discovery.rpcPort) {
    const tcpProbe = options.probeTcp ?? probeTcpLoopback;
    const reachable = await tcpProbe(discovery.rpcPort, timeoutMs);
    return reachable ? { valid: true, reason: 'rpc-verified' } : { valid: false, reason: 'pid-reused-rpc-unreachable' };
  }

  return { valid: false, reason: 'pid-reused-rpc-unreachable' };
}

function createAbsentDiscoveryError(runtimeRoot: string, reason: string): Error {
  return Object.assign(new Error(`no core is running (${runtimeRoot}: ${reason})`), {
    name: 'CoreDiscoveryError',
    code: 'absent',
  });
}

export interface StalePidGuardOptions<T extends DiscoveryLike> extends VerifyServingCoreOptions {
  readonly runtimeRoot: string;
  /** Optional fast-path check: when true (e.g., PID matches the child owned by this process), skips network probing. */
  readonly isOwnedLivePid?: (pid: number) => boolean;
  /** Custom verifier override for tests. */
  readonly verify?: (discovery: T, options: VerifyServingCoreOptions) => Promise<StalePidVerificationResult>;
  readonly onStaleDetected?: (discovery: T, result: StalePidVerificationResult) => void;
}

/**
 * Wraps a discovery reader so a stale `serving` record whose PID is dead or reused by an unrelated process
 * is reported as `CoreDiscoveryError(code='absent')`, allowing `ensureCore` to launch a fresh core cleanly.
 */
export function wrapDiscoveryWithStalePidGuard<T extends DiscoveryLike>(
  readDiscovery: () => Promise<T>,
  options: StalePidGuardOptions<T>
): () => Promise<T> {
  const verify = options.verify ?? verifyServingCoreDiscovery;
  return async () => {
    const state = await readDiscovery();
    if (state.state !== 'serving' || state.pid === null || !Number.isInteger(state.pid)) {
      return state;
    }
    if (options.isOwnedLivePid?.(state.pid)) {
      return state;
    }
    const result = await verify(state, options);
    if (result.valid) return state;
    options.onStaleDetected?.(state, result);
    throw createAbsentDiscoveryError(options.runtimeRoot, `stale serving pid ${state.pid} (${result.reason})`);
  };
}
