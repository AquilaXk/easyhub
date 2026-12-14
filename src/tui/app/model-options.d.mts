export interface ModelRecencyEntry {
  readonly id?: string;
  readonly model?: string;
  readonly provider?: string;
  readonly releasedAt?: string | number | null;
  readonly createdAt?: string | number | null;
  readonly [key: string]: unknown;
}

export function parsedModelVersion(id: unknown): readonly number[];
export function releaseTime(m: ModelRecencyEntry | null | undefined): number;
export function isClaudeModel(m: ModelRecencyEntry | null | undefined): boolean;
export function modelVersion(m: ModelRecencyEntry | null | undefined): readonly number[];
export function compareModelVersion(a: ModelRecencyEntry, b: ModelRecencyEntry): number;
export function compareModelRecency(a: ModelRecencyEntry, b: ModelRecencyEntry): number;
export function modelFamily(m: ModelRecencyEntry | null | undefined): string;
export function modelContextWindow(m: ModelRecencyEntry | null | undefined): number;
export function formatContextWindow(tokens: unknown): string;
export function modelFamilyLimit(provider: unknown, family: unknown): number;
export function normalizeModelOptions<T extends ModelRecencyEntry>(models: readonly T[]): T[];
export function providerDisplayName(provider: unknown): string;
export function resolveProviderDisplayName(
  provider: unknown,
  providerNames?: Map<string, string> | Record<string, string> | null
): string;
export function loadProviderDisplayNames(store: unknown): Promise<Map<string, string>>;
export function catalogProviderDisplayNames(
  models: readonly ModelRecencyEntry[],
  setupNames?: Map<string, string> | Record<string, string> | null
): Map<string, string>;
export function loadProviderCatalogFailures(store: unknown): Promise<Record<string, unknown>>;
export function buildCatalogFailureItems(
  failures: Record<string, unknown>,
  models: readonly ModelRecencyEntry[],
  providerNames?: Map<string, string> | Record<string, string> | null
): unknown[];
export function providerDisplayRank(provider: unknown): number;
export function effortDisplayLabel(value: unknown): string;
export function fastDisplayLabel(enabled?: boolean): string;
export function modelDescription(m: ModelRecencyEntry): string;
export function buildModelProviderItems(
  models: readonly ModelRecencyEntry[],
  currentRoute?: Record<string, unknown> | null,
  providerNames?: Map<string, string> | Record<string, string> | null
): unknown[];
export function buildProviderModelItems(
  models: readonly ModelRecencyEntry[],
  provider: string,
  currentRoute?: Record<string, unknown> | null
): unknown[];
export function routeLabel(
  route: Record<string, unknown> | null | undefined,
  providerNames?: Map<string, string> | Record<string, string> | null
): string;
export function routeModelLabel(route: Record<string, unknown> | null | undefined): string;
export function agentModelProfile(route: Record<string, unknown> | null | undefined): string;
export function agentModelParts(route: Record<string, unknown> | null | undefined): string[];
export function routeFromModel(model: ModelRecencyEntry, effort?: string | null): Record<string, unknown>;
