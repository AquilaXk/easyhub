export interface SlashCommandMeta {
  readonly name: string;
  readonly aliases?: readonly string[];
  readonly description?: string;
  readonly args?: string;
  readonly [key: string]: unknown;
}

export const SLASH_COMMANDS: readonly SlashCommandMeta[];
export function slashQuery(value: unknown): string;
export function slashCommandMatches(command: SlashCommandMeta, query: string): boolean;
export function compareSlashCommands(a: SlashCommandMeta, b: SlashCommandMeta): number;
export function overlayBlocksGlobalTranscriptScroll(owner?: Record<string, unknown>): boolean;
export function recognisedSlashToken(text: unknown): string | null;
export function recognisedAgentRoomSlash(text: unknown): boolean;
export function normalizeSlashCommandName(cmd: unknown): string;
export function slashCommandTokenForPaletteAccept(command: SlashCommandMeta, draftValue?: string): string;
export function slashArgumentHint(value: unknown): string;
