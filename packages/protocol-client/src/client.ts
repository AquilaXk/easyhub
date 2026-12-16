// Production client for the frozen API (api.ts); the shared conformance suite (conformance/*.json) runs against it.
// Each feed folds on its own promise chain, so a slow blob read on one thread never delays another thread or the app feed.
// The implementation lives under client/ by responsibility: errors, values, store, support, op bookkeeping, blobs and the engine.
import type { Connect, ConnectOptions, Json, ProtocolClient } from './api.ts';
import { Engine } from './client/engine.ts';

export { ClientFailure, setClientFailureText } from './client/errors.ts';
export { isBlobStub, isTextMedia, ladderDelay, uuidv7 } from './client/values.ts';

export const connect: Connect = async <S>(options: ConnectOptions<S>) => {
  const engine = new Engine(options as unknown as ConnectOptions<Json>);
  await engine.start();
  return engine as unknown as ProtocolClient<S>;
};
