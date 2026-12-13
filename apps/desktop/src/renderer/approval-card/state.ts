import { useEffect, useState, useSyncExternalStore } from 'react';

import type { DesktopBrowserLoginStatus, ToolApprovalDecision } from '../../shared/contract';
import {
  agentHomeSessionId,
  MIXY_AGENT_ID,
} from '../../shared/desktop-runtime/runtime/agent/orchestrator/session/agent-home.mjs';
import { agentHomeTitle } from '../agent-contacts-model';
import { actionLabel, approvalCardModel, approvalChainLabel, toolActionNoun } from '../approval-card-model';
import type { Approval, TranscriptItem } from '../desktop-types';
import { t } from '../i18n';
import { carriedLatest } from '../list-carry';
import { useSessionTitle } from '../session-glance-store';
import { useDesktopStatus } from '../settings/use-desktop-status';
import { useSidebarReferences } from '../sidebar-reference-cache';
import { asRecord } from '../text-format';

export type ApprovalCardProps = {
  approval: Approval;
  /** true: recorded; false: another device already answered (the rows stay
   *  disabled until the request leaves the snapshot). */
  resolve: (decision: ToolApprovalDecision) => Promise<unknown>;
  /** Agent mode: the card narrows to the bubble column with QuestionCard. */
  agentMode?: boolean;
  /** Answered on another device: shown disabled with who answered. */
  settled?: { approved: boolean; device: string } | null;
  /** The corner text (a held request: its run and the time left). */
  meta?: string;
  /** "1/2" when more requests wait behind this one. */
  queue?: string;
  /** The chat showing the card: no "세션 열기" to the chat it is already in. */
  hostSessionId?: string;
};

const AGENT_KEYS = ['agents'] as const;

export const desktopApi = () => (typeof window === 'undefined' ? undefined : window.easyhubDesktop);

/** The "save sign-ins typed in chat" setting (`saveChatLogins`, on unless
 *  set off): the default of a sign-in card's save box. `null` while the
 *  stored value is unknown (not loaded yet, or its read failed): the box is
 *  not offered and nothing is saved until the setting arrives, which every
 *  settings announcement reads again. */
export function useSaveChatLogins(enabled: boolean): boolean | null {
  const api = desktopApi();
  const settings = useDesktopStatus(api, 'settings', enabled);
  return settings ? settings.saveChatLogins !== false : null;
}

/** An agent's display name (its home tab title); its id until the catalog has it. */
export function useAgentName(agentId: string): string {
  const api = desktopApi();
  const { values } = useSidebarReferences(api, AGENT_KEYS, Boolean(agentId));
  return agentHomeTitle(agentHomeSessionId(agentId) || '', values.agents) || agentId;
}

/** Who the card names as the requester. A bot's chat (agent mode) names the bot,
 *  Mixy included; a coding session is the Lead's (the runtime tags it 'lead'), so
 *  it goes unnamed in the head and reads "Lead" in the remember row. Any other
 *  agent the request names is still named. A sub-agent's request names its
 *  chain from the top-level chat down ("사무관 › Worker", "Lead › Reviewer"),
 *  wherever the card shows. */
export function useRequester(
  approval: Approval,
  agentMode: boolean
): { agentName: string; headAgent: string; faceAgentId: string } {
  const agentId = String(approval.agentId || '');
  const named = agentMode || (agentId !== '' && agentId !== MIXY_AGENT_ID);
  const name = useAgentName(agentId || MIXY_AGENT_ID);
  // The face is the bot's own; a coding session's Lead shows the LEAD mark.
  const faceAgentId = named ? agentId || MIXY_AGENT_ID : '';
  const requester = named
    ? { agentName: name, headAgent: name, faceAgentId }
    : { agentName: t('Lead'), headAgent: '', faceAgentId };
  const chain = approvalChainLabel(approval.chain);
  return chain ? { ...requester, headAgent: chain } : requester;
}

export function approvalHandoffTarget(
  approval: Approval,
  hostSessionId: string
): { sessionId: string; title: string; agentId: string } | null {
  const handoff = asRecord(approval.handoff);
  const sessionId = String(approval.sessionId || '');
  if (!handoff || !sessionId || sessionId === hostSessionId) return null;
  return { sessionId, title: String(handoff.title || ''), agentId: String(handoff.agentId || '') };
}

export function useHandoffChip(
  target: ReturnType<typeof approvalHandoffTarget>
): { name: string; agentId?: string } | null {
  const title = useSessionTitle(target?.sessionId ?? '', target?.title || t('Session'));
  const bot = useAgentName(target?.agentId ?? '');
  if (!target) return null;
  return target.agentId ? { name: bot, agentId: target.agentId } : { name: title };
}

export function useOwnerChip(
  approval: Approval,
  hostSessionId: string,
  chain: string
): { name: string; agentId?: string } | null {
  const sessionId = String(approval.sessionId || '');
  const shownIn = hostSessionId || String(approval.surfaceSessionId || '') || sessionId;
  const differs = Boolean(sessionId) && shownIn !== sessionId;
  const handoffChip = useHandoffChip(differs ? approvalHandoffTarget(approval, shownIn) : null);
  const title = useSessionTitle(differs ? sessionId : '', t('Session'));
  if (!differs) return null;
  return handoffChip ?? { name: chain || title };
}

// ✕ ("decide later") and a takeover's readiness outlive a remount (a
// virtualized row scrolled away and back) for as long as the request is pending.
export const laterIds = new Set<string>();
const controlReadyIds = new Set<string>();
// How each login takeover's window last ended, across remounts of its card.
export const loginStatuses = new Map<string, DesktopBrowserLoginStatus>();
// Each remembered approval id's own session id (never a host chat displaying another session's card).
const approvalOwners = new Map<string, string>();

// Held requests: which pending home-thread rows already settled. The row that
// settles one arrives later in the same thread; the conversation publishes the
// settled ids per session so the earlier row's card can fold away.
const heldSettled = new Map<string, ReadonlyMap<string, string>>();
const heldReaders = new Map<string, number>();
const heldListeners = new Set<() => void>();
const subscribeHeld = (listener: () => void) => {
  heldListeners.add(listener);
  return () => heldListeners.delete(listener);
};

export function noteApprovalOwner(id: string, ownerSessionId: string): void {
  if (!id || !ownerSessionId) return;
  approvalOwners.set(id, ownerSessionId);
}

/** The request was decided: what its card remembered for a remount goes. */
export function releaseApprovalCardState(id: string): void {
  if (!id) return;
  laterIds.delete(id);
  controlReadyIds.delete(id);
  loginStatuses.delete(id);
  approvalOwners.delete(id);
}

/** Releases every approval card remount state and held-request settlement belonging to `sessionId`. */
export function releaseApprovalSessionState(sessionId: string): void {
  if (!sessionId) return;
  for (const [id, owner] of [...approvalOwners]) {
    if (owner === sessionId) releaseApprovalCardState(id);
  }
  if (heldSettled.delete(sessionId)) {
    for (const listener of heldListeners) listener();
  }
}

/** Once the request ended (decided here or answered elsewhere) its card's remount memory goes. */
export function useApprovalCardEnd(id: string, ended: boolean): void {
  useEffect(() => {
    if (ended) releaseApprovalCardState(id);
  }, [ended, id]);
}

/** A takeover starts only once this PC reports the agent stopped (takeover-gate.ts);
 *  a client without that boundary (a paired phone) has nothing to wait for. */
export function useControlReady(id: string, sessionId: string, takeover: boolean): boolean {
  const awaits = takeover && Boolean(sessionId && window.easyhubDesktop?.takeoverReady);
  const [ready, setReady] = useState(() => !awaits || controlReadyIds.has(id));
  useEffect(() => {
    if (ready || !awaits) return;
    let live = true;
    void Promise.resolve(window.easyhubDesktop?.takeoverReady?.(sessionId, id)).then((value) => {
      if (!value || !live) return;
      controlReadyIds.add(id);
      noteApprovalOwner(id, sessionId);
      setReady(true);
    });
    return () => {
      live = false;
    };
  }, [ready, awaits, sessionId, id]);
  return ready;
}

/** What an approval decided, named for the one line that reports it after
 *  another device answered ("Send an email"). */
export function approvalRecordLabel(approval: Approval): string {
  const model = approvalCardModel(approval);
  if (model.kind === 'outbound') return actionLabel(model.action);
  return (model.kind === 'approval' && toolActionNoun(String(approval.name || ''))) || model.title;
}

/** Retains `sessionId`'s held-settlement table while a conversation pane shows it; drops it when the last pane leaves. */
export function retainHeldSettlements(sessionId: string): () => void {
  if (!sessionId) return () => {};
  heldReaders.set(sessionId, (heldReaders.get(sessionId) ?? 0) + 1);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const remaining = (heldReaders.get(sessionId) ?? 1) - 1;
    if (remaining > 0) {
      heldReaders.set(sessionId, remaining);
      return;
    }
    heldReaders.delete(sessionId);
    if (heldSettled.delete(sessionId)) {
      for (const listener of heldListeners) listener();
    }
  };
}

/** Record the settled held requests of `sessionId`'s transcript (`status|device`). */
export function publishHeldSettlements(sessionId: string, items: readonly TranscriptItem[]): void {
  const next = heldSettlementsOf(items);
  const previous = heldSettled.get(sessionId) ?? NO_SETTLEMENTS;
  if (previous === next) return;
  if (previous.size === next.size && [...next].every(([key, value]) => previous.get(key) === value)) return;
  if (next.size) heldSettled.set(sessionId, next);
  else heldSettled.delete(sessionId);
  for (const listener of heldListeners) listener();
}

const NO_SETTLEMENTS: ReadonlyMap<string, string> = new Map();
/** The settled held requests of a transcript, each as its newest row states it (`status|device`), carried on from the
 *  list a frame made it from (list-carry.ts). */
const heldSettlementsOf = carriedLatest((item: TranscriptItem) => {
  const held = asRecord(item?.heldRequest);
  if (!held?.id || held.status === 'pending') return undefined;
  return [String(held.id), `${held.status}|${String(held.device || '')}`] as const;
});

export function useHeldSettledKey(sessionId: string, id: string): string {
  return useSyncExternalStore(
    subscribeHeld,
    () => heldSettled.get(sessionId)?.get(id) ?? '',
    () => ''
  );
}
