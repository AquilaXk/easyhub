import type { SentClaim, TransportSink } from '../../../../packages/protocol-client/src/index.ts';
import type { CarrierDeparture } from '../../../desktop/src/renderer/remote-transport-peer.ts';
import { type RelayE2EEChannel, RelayE2EEFrameTooLargeError } from '../../../desktop/src/shared/remote-e2ee.ts';
import { RELAY_FRAME_TOO_LARGE } from '../../../desktop/src/shared/remote-payload-limit.ts';
import { FRAME_NOT_SENT_MESSAGE } from '../../../desktop/src/shared/remote-transport.ts';
import type { RelayConnectorDeps } from '../relay-connector.ts';
import { buildPayloadTooLargeErrorFrame } from './protocol.ts';

export interface SentReceipt {
  readonly left?: () => void;
  readonly notLeft?: (error: Error) => void;
}

export function createSentReceipt(isRequest: boolean, claim?: SentClaim): SentReceipt {
  if (!isRequest || !claim) return {};
  let left: (() => void) | undefined;
  let notLeft: ((error: Error) => void) | undefined;
  const receipt = new Promise<void>((resolve, reject) => {
    left = resolve;
    notLeft = reject;
  });
  receipt.catch(() => {});
  claim(receipt);
  return { left, notLeft };
}

export interface LegacySendContext {
  readonly channel: RelayE2EEChannel;
  readonly binaryFrames: boolean;
  readonly ceilings: { readonly binary: number; readonly text: number };
  readonly text: string;
  readonly isRequest: boolean;
  readonly requestId: unknown;
  readonly inflight: Set<unknown>;
  readonly sink: TransportSink;
  readonly deps: RelayConnectorDeps;
  readonly wsDeparture: CarrierDeparture;
  readonly isFinished: () => boolean;
  readonly sendPlain: (data: string | Uint8Array) => void;
  readonly receipt: SentReceipt;
}

export async function sealAndSendLegacyFrame(ctx: LegacySendContext): Promise<void> {
  const { channel, binaryFrames, ceilings, text, isRequest, requestId, inflight, sink, deps, wsDeparture, receipt } =
    ctx;
  const limit = binaryFrames ? ceilings.binary : ceilings.text;
  let sealed: string | Uint8Array<ArrayBuffer>;
  try {
    sealed = binaryFrames
      ? await channel.encryptSerializedBinary(text, limit)
      : await channel.encryptSerializedJson(text, limit);
  } catch (error) {
    if (error instanceof RelayE2EEFrameTooLargeError) {
      if (isRequest) inflight.delete(requestId);
      if (ctx.isFinished()) {
        receipt.notLeft?.(new Error(FRAME_NOT_SENT_MESSAGE));
        return;
      }
      const { message, frame } = buildPayloadTooLargeErrorFrame(requestId, error.wireBytes, error.limit);
      receipt.notLeft?.(new Error(message));
      if (isRequest) sink.frame(frame);
      if (!ctx.isFinished()) {
        deps.resyncHint?.({
          resync: 1,
          error: RELAY_FRAME_TOO_LARGE,
          bytes: error.wireBytes,
          limit: error.limit,
        });
      }
      return;
    }
    throw error;
  }
  // The leg may have ended while the frame was sealing: it never reaches the relay, and its call is not told it left.
  if (ctx.isFinished()) {
    receipt.notLeft?.(new Error(FRAME_NOT_SENT_MESSAGE));
    return;
  }
  ctx.sendPlain(sealed);
  if (receipt.left) {
    void wsDeparture
      .since(wsDeparture.position())
      .then(receipt.left, (error: unknown) => receipt.notLeft?.(error as Error));
  }
}
