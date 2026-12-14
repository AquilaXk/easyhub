export interface ContextCategoryMeta {
  readonly key: string;
  readonly label: string;
}

export const CONTEXT_CATEGORIES: readonly ContextCategoryMeta[];

export interface ContextCategoryWeight {
  key: string;
  tokens: number;
}

export interface ContextMap {
  cells: string[];
  blockTokens: number;
  scaleTokens: number;
  occupied: number;
  overflow: boolean;
}

export function contextShares(weights: readonly number[], total: number): number[];
export function buildContextMap(
  categories: readonly ContextCategoryWeight[],
  options?: { windowTokens?: number; cells?: number; fit?: boolean }
): ContextMap;
