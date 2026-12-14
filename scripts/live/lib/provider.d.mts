export interface ScriptedProviderServer {
  readonly baseURL: string;
  readonly port: number;
  readonly requests: unknown[];
  readonly state: {
    readonly queue: object[];
    readonly routes: unknown[];
    decide: unknown;
    callSeq: number;
  };
  chats(): unknown[];
  nextRequest(): Promise<unknown>;
  close(): Promise<void>;
}

export interface ProviderControlClient {
  readonly baseURL: string;
  push(answers: object[]): Promise<unknown>;
  route(match: unknown, answers: object[]): Promise<unknown>;
  reset(): Promise<unknown>;
  requests(since?: number): Promise<unknown>;
}

export function startProvider(): Promise<ScriptedProviderServer>;
export function providerControl(baseURL: string): ProviderControlClient;
export function providerConfig(baseURL: string): { agent: { providers: Record<string, unknown> } };
export function lastToolResults(body: unknown): string[];
