import type { ComponentProps } from 'react';
import { resolveExternalSenderTag } from './transcript-primitives';
import { TranscriptRow } from './transcript-row';

export type TranscriptAssistantRowProps = ComponentProps<typeof TranscriptRow> & { live: boolean };

/** Keep the same Markdown subtree when a live row becomes a completed row. */
export function TranscriptAssistantRow({ live, ...props }: TranscriptAssistantRowProps) {
  const externalSender = resolveExternalSenderTag(props.item);
  return (
    <div
      className="transcript-live-part"
      data-streaming-tail={live ? 'true' : undefined}
      data-sender-kind={externalSender?.kind}
    >
      <TranscriptRow {...props} />
    </div>
  );
}
