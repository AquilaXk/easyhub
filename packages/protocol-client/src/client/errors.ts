// Protocol client failures: one error type, its detail, and the sentence a host shows for it.
import type { ClientError, ClientErrorDetail, ErrorData, JsonRpcErrorBody } from '../api.ts';

let failureText: ((detail: ClientErrorDetail) => string | undefined) | undefined;
/** The sentence a person is shown for a failure, in the host's language: installed once per realm by the host that displays failures.
 *  `undefined` keeps the library's own message; without it a failure other than `rpc` and `requestTimeout` says its kind. */
export function setClientFailureText(text: (detail: ClientErrorDetail) => string | undefined): void {
  failureText = text;
}

function defaultFailureMessage(detail: ClientErrorDetail): string {
  if (detail.kind === 'rpc') {
    return `${detail.code} ${detail.reason ?? ''} ${detail.message}${refusedArgument(detail.data)}`;
  }
  if (detail.kind === 'requestTimeout') return `The core did not answer ${detail.method} in time.`;
  return detail.kind;
}

export class ClientFailure extends Error implements ClientError {
  readonly detail: ClientErrorDetail;
  constructor(detail: ClientErrorDetail) {
    super(failureText?.(detail) ?? defaultFailureMessage(detail));
    this.name = 'ClientError';
    this.detail = detail;
  }
}
export const fail = (detail: ClientErrorDetail): ClientFailure => new ClientFailure(detail);

/** A refused argument's sentence, for the message a person sees: the core's `expected` names what the field had to hold (for a
 *  lone surrogate, the field itself). */
function refusedArgument(data: ErrorData | undefined): string {
  const fields = data as { reason?: unknown; expected?: unknown } | undefined;
  return fields?.reason === 'invalidParams' && typeof fields.expected === 'string' && fields.expected
    ? `: ${fields.expected}`
    : '';
}
export const rpcFailure = (e: JsonRpcErrorBody): ClientFailure => {
  const data = e.data as ErrorData | undefined;
  return fail({ kind: 'rpc', code: e.code, reason: data?.reason, message: e.message, data });
};
export const detailOf = (e: unknown): ClientErrorDetail =>
  e instanceof ClientFailure ? e.detail : { kind: 'protocolViolation', what: String(e) };
export const isConnectionEnd = (d: ClientErrorDetail): boolean =>
  d.kind === 'connectionLost' || d.kind === 'clientClosed';

export function blobError(e: unknown): unknown {
  const d = detailOf(e);
  if (d.kind === 'rpc' && d.data?.reason === 'blobNotFound')
    return fail({ kind: 'blobNotFound', digest: d.data.digest });
  if (d.kind === 'rpc' && d.data?.reason === 'blobCorrupt') return fail({ kind: 'blobCorrupt', digest: d.data.digest });
  return e;
}
