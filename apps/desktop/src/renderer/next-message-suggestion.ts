// Next-message suggestion: after a reply, one background side question asks the
// session's own model what the user would type next. The state flow lives here,
// free of React; the composer shows the text as its placeholder.
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { answerText, type BtwInvoke } from './btw-side-question';
import { getNextMessageSuggestion, subscribeNextMessageSuggestion } from './next-message-suggestion-preference';

export const NEXT_MESSAGE_PROMPT =
  'Predict the message the user would most naturally send next in this conversation. Reply with that message only, written as the user, in the language the user writes in, on one line of 2 to 12 words. Do not answer, evaluate or explain anything. If no next message is obvious, reply with nothing at all.';

// WHY: Keeps ghost-text placeholder suggestions to one short, sendable line.
const MAX_SUGGESTION_LENGTH = 100;
// WHY: Caps background next-message guesses so a stalled provider call cancels cleanly instead of lingering.
export const SUGGESTION_TIMEOUT_MS = 15_000;
// WHY: Short autocomplete predictions must stay bounded to low reasoning effort.
export const SUGGESTION_REASONING_EFFORT = 'low' as const;

export type SuggestionReasoningEffort = typeof SUGGESTION_REASONING_EFFORT;
export type SuggestionRuntimeCancelReason = 'typing' | 'timeout';

export interface SuggestionRequestPolicy {
  readonly timeoutMs: number;
  readonly reasoningEffort: SuggestionReasoningEffort;
}

export interface SuggestionControllerOptions {
  /** Bounded timeout in ms (clamped to 1..SUGGESTION_TIMEOUT_MS). */
  timeoutMs?: number;
  reasoningEffort?: SuggestionReasoningEffort;
  /** Optional hook replacing default `cancelSide` runtime dispatch on typing/timeout cancellation. */
  cancelRuntime?: (sessionId: string, reason: SuggestionRuntimeCancelReason) => unknown;
  /** Optional observer notified with the active policy and per-request AbortSignal before dispatch. */
  onRequestPolicy?: (sessionId: string, policy: SuggestionRequestPolicy, signal: AbortSignal) => void;
  setTimeout?: typeof setTimeout;
  clearTimeout?: typeof clearTimeout;
}

/** The reply as a suggestion, or '' when it is not one line a user would send. */
export function usableSuggestion(reply: string): string {
  const text = reply
    .trim()
    .replace(/^["'“‘「]+|["'”’」]+$/g, '')
    .trim();
  if (!text || text.includes('\n') || text.length > MAX_SUGGESTION_LENGTH) return '';
  // A bracketed reply is a note about the guess, not the guess.
  if (/^[([]/.test(text)) return '';
  return text;
}

function clampTimeoutMs(value: number | undefined): number {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) return SUGGESTION_TIMEOUT_MS;
  return Math.max(1, Math.min(SUGGESTION_TIMEOUT_MS, Math.round(value)));
}

export function createSuggestionController(
  invoke: BtwInvoke,
  onChange: (text: string) => void,
  options: SuggestionControllerOptions = {}
) {
  const scheduleTimer = options.setTimeout ?? setTimeout;
  const cancelTimer = options.clearTimeout ?? clearTimeout;
  const requestPolicy: SuggestionRequestPolicy = Object.freeze({
    timeoutMs: clampTimeoutMs(options.timeoutMs),
    reasoningEffort: options.reasoningEffort ?? SUGGESTION_REASONING_EFFORT,
  });

  let text = '';
  let ticket = 0;
  let inFlight: {
    ticket: number;
    sessionId: string;
    controller: AbortController;
    timer: ReturnType<typeof setTimeout> | null;
  } | null = null;

  const publish = (next: string) => {
    if (next === text) return;
    text = next;
    onChange(next);
  };

  const clearInFlight = (reason: 'drop' | SuggestionRuntimeCancelReason): string | null => {
    const active = inFlight;
    if (!active) return null;
    inFlight = null;
    if (active.timer !== null) {
      cancelTimer(active.timer);
      active.timer = null;
    }
    if (!active.controller.signal.aborted) {
      active.controller.abort(reason);
    }
    return active.sessionId;
  };

  const dispatchRuntimeCancel = (sessionId: string, reason: SuggestionRuntimeCancelReason): void => {
    const run = options.cancelRuntime
      ? () => options.cancelRuntime?.(sessionId, reason)
      : () => invoke({ capability: 'cancelSide', sessionId, args: [{ backgroundOnly: true }] });
    void Promise.resolve().then(run).catch(() => undefined);
  };

  /**
   * Forgets the suggestion and any answer on its way. Nothing is cancelled on the runtime: the session has one side
   * run, which by now may be a question the user asked on another surface; the runtime ends a guess when a turn starts.
   */
  const drop = () => {
    ticket += 1;
    clearInFlight('drop');
    publish('');
  };

  /**
   * Dedicated cancellation path when the user begins typing in the composer: aborts any in-flight background guess
   * and signals the runtime to cancel it without touching unrelated idle state.
   */
  const cancelForTyping = () => {
    ticket += 1;
    const cancelledSession = clearInFlight('typing');
    publish('');
    if (cancelledSession) {
      dispatchRuntimeCancel(cancelledSession, 'typing');
    }
  };

  const request = (sessionId: string) => {
    drop();
    const mine = ticket;
    const controller = new AbortController();
    const entry: NonNullable<typeof inFlight> = {
      ticket: mine,
      sessionId,
      controller,
      timer: null,
    };
    inFlight = entry;
    options.onRequestPolicy?.(sessionId, requestPolicy, controller.signal);

    entry.timer = scheduleTimer(() => {
      if (inFlight !== entry) return;
      ticket += 1;
      const timedOutSession = clearInFlight('timeout');
      publish('');
      if (timedOutSession) {
        dispatchRuntimeCancel(timedOutSession, 'timeout');
      }
    }, requestPolicy.timeoutMs);
    (entry.timer as { unref?: () => void }).unref?.();

    let invocation: Promise<unknown>;
    try {
      invocation = Promise.resolve(invoke({ capability: 'askSide', sessionId, args: [NEXT_MESSAGE_PROMPT, true] }));
    } catch (error) {
      if (inFlight === entry) {
        if (entry.timer !== null) {
          cancelTimer(entry.timer);
          entry.timer = null;
        }
        inFlight = null;
      }
      invocation = Promise.reject(error);
    }

    return invocation
      .then(
        (result) => {
          if (mine === ticket && !controller.signal.aborted) {
            publish(usableSuggestion(answerText(result)));
          }
        },
        // A refused or failed guess shows nothing.
        () => undefined
      )
      .finally(() => {
        if (inFlight === entry) {
          if (entry.timer !== null) {
            cancelTimer(entry.timer);
            entry.timer = null;
          }
          inFlight = null;
        }
      });
  };

  return {
    request,
    drop,
    cancelForTyping,
    current: () => text,
    signal: () => inFlight?.controller.signal ?? null,
    policy: () => requestPolicy,
  };
}

/** One suggestion per finished turn of this session. `idle` = the composer is empty and free to show one. */
export function useNextMessageSuggestion({
  sessionId,
  turnBusy,
  idle,
  typing = false,
}: {
  sessionId: string | undefined;
  turnBusy: boolean;
  idle: boolean;
  typing?: boolean;
}) {
  const enabled = useSyncExternalStore(subscribeNextMessageSuggestion, getNextMessageSuggestion, () => false);
  const [text, setText] = useState('');
  const controller = useRef<ReturnType<typeof createSuggestionController> | null>(null);
  controller.current ||= createSuggestionController(
    (request) => window.easyhubDesktop.invokeCapability(request),
    setText
  );
  const api = controller.current;
  // Leaving the session (or unmounting) drops the text and the answer on its way.
  // biome-ignore lint/correctness/useExhaustiveDependencies: sessionId is the reset trigger; the body does not read it
  useEffect(() => api.drop, [api, sessionId]);
  const last = useRef({ sessionId, turnBusy });
  useEffect(() => {
    const finished = last.current.sessionId === sessionId && last.current.turnBusy && !turnBusy;
    last.current = { sessionId, turnBusy };
    if (!enabled || !idle || turnBusy) {
      if (typing && !turnBusy) api.cancelForTyping();
      else api.drop();
    } else if (finished && sessionId) {
      void api.request(sessionId);
    }
  }, [api, enabled, idle, sessionId, turnBusy, typing]);
  /** Hands the shown suggestion over and clears it; '' when none shows. */
  const take = useCallback(() => {
    const current = api.current();
    if (current) api.drop();
    return current;
  }, [api]);
  return { text, take };
}
