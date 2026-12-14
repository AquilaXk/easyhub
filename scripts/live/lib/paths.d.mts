export const REPO_ROOT: string;
export const DESKTOP_DIR: string;
export const CUSTOM: string;
export const INSTANCE_NAME: string;

export interface ResolvedLivePaths {
  repoRoot: string;
  desktopDir: string;
  coreExe: string;
  isoRoot: string;
  electronDist: string | undefined;
  ortLibrary: string | null;
  out: string | undefined;
  args: Record<string, string | boolean>;
}

export function parseLiveArgs(argv: readonly string[]): Record<string, string | boolean>;
export function findOrtLibrary(options?: {
  desktopDir?: string;
  repoRoot?: string;
  platform?: NodeJS.Platform;
  arch?: string;
  exists?: (path: string) => boolean;
}): string | null;
export function resolveLivePaths(options?: {
  argv?: readonly string[];
  env?: NodeJS.ProcessEnv;
  exists?: (path: string) => boolean;
  platform?: NodeJS.Platform;
  arch?: string;
}): ResolvedLivePaths;
