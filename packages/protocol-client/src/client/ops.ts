// Reconciles unanswered protocol mutations across a connection loss (protocol.md section 9): one op/status per scope.
import type { OpStatusEntry } from '@easyhub/protocol';
import type { ClientErrorDetail, Json, JsonRpcErrorBody, MethodInfo, SentClaim } from '../api.ts';
import { methodInfo } from '../method-table.ts';
import { type ClientFailure, detailOf, fail, isConnectionEnd, rpcFailure } from './errors.ts';
import type { CallLimit } from './support.ts';
import { INTERNAL, startsControlThread } from './support.ts';

interface Unanswered {
  readonly method: string;
  readonly params: Json;
  readonly info: MethodInfo;
  readonly scope: string;
  readonly resolve: (v: Json) => void;
  readonly reject: (e: ClientFailure) => void;
}

/** What the op book needs of the running engine. */
export interface OpBookHost {
  readonly terminal: ClientErrorDetail | undefined;
  run(
    method: string,
    params: Json,
    info: MethodInfo,
    sync?: (v: Json) => void,
    stay?: boolean,
    onSent?: SentClaim,
    limit?: CallLimit
  ): Promise<Json>;
  holdStarted(reply: Json, subscribed: boolean): Promise<Json>;
}

export class OpBook {
  private readonly unanswered = new Map<string, Unanswered>();
  private readonly host: OpBookHost;

  constructor(host: OpBookHost) {
    this.host = host;
  }

  /** Rejects every parked mutation with `detail` and clears the book (the client is ending). */
  rejectAll(detail: ClientErrorDetail): void {
    for (const u of [...this.unanswered.values()]) u.reject(fail(detail));
    this.unanswered.clear();
  }

  awaitReconcile(method: string, params: Json, info: MethodInfo): Promise<Json> {
    if (this.host.terminal) return Promise.reject(fail(this.host.terminal));
    const opId = (params as { opId: string }).opId;
    const scope = info.opScope(params);
    if (scope === undefined)
      return Promise.reject(fail({ kind: 'protocolViolation', what: `${method}: op scope field missing` }));
    return new Promise((resolve, reject) => {
      this.unanswered.set(opId, { method, params, info, scope, resolve, reject });
    });
  }

  /** One independent `op/status` per scope: a slow scope never holds back another. */
  reconcileOps(): void {
    const byScope = new Map<string, string[]>();
    for (const [opId, u] of this.unanswered) byScope.set(u.scope, [...(byScope.get(u.scope) ?? []), opId]);
    for (const [scope, opIds] of byScope) void this.reconcileScope(scope, opIds);
  }

  /** `op/status` is an ordinary call (ready wait, `-32001` retry). The end of the connection leaves the scope parked for the
   * next reconnect's reconciliation; any other failure ends the scope's parked calls with `opOutcomeUnknown`. */
  private async reconcileScope(scope: string, opIds: string[]): Promise<void> {
    let entries: OpStatusEntry[];
    try {
      const reply = await this.host.run(
        'op/status',
        { scope, opIds, fence: true },
        methodInfo('op/status') ?? INTERNAL
      );
      entries = (reply as unknown as { ops: OpStatusEntry[] }).ops;
      if (!Array.isArray(entries)) throw fail({ kind: 'protocolViolation', what: 'op/status without ops' });
    } catch (e) {
      const cause = detailOf(e);
      if (isConnectionEnd(cause)) return;
      for (const opId of opIds) {
        const u = this.unanswered.get(opId);
        if (!u) continue;
        this.unanswered.delete(opId);
        u.reject(fail({ kind: 'opOutcomeUnknown', opId, state: 'statusFailed', cause }));
      }
      return;
    }
    for (const opId of opIds) {
      const u = this.unanswered.get(opId);
      if (!u) continue;
      this.unanswered.delete(opId);
      const e = entries.find((x) => x.opId === opId);
      if (!e) u.reject(fail({ kind: 'protocolViolation', what: `op/status omitted ${opId}` }));
      else this.settle(u, e);
    }
  }

  private settle(u: Unanswered, e: OpStatusEntry): void {
    switch (e.state) {
      case 'applied':
        if (startsControlThread(u.method, u.params))
          return void this.host.holdStarted((e.result ?? null) as Json, false).then(u.resolve, u.reject);
        u.resolve(e.result ?? null);
        return;
      case 'rejected':
        u.reject(rpcFailure(e.error as unknown as JsonRpcErrorBody));
        return;
      case 'inProgress':
        // Same opId and payload: the core attaches the request to the running execution (protocol.md §9.3).
        this.host
          .run(u.method, u.params, u.info)
          .then((r) => (startsControlThread(u.method, u.params) ? this.host.holdStarted(r, false) : r))
          .then(u.resolve, u.reject);
        return;
      case 'notApplied':
        u.reject(fail({ kind: 'opNotApplied', opId: e.opId }));
        return;
      default:
        u.reject(fail({ kind: 'opOutcomeUnknown', opId: e.opId, state: e.state }));
    }
  }
}
