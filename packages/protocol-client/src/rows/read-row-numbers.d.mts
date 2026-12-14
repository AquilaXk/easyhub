export const READ_LINE_NO_SEP: '→';

export interface ReadSourceWindow {
  content: string;
  totalLines?: number;
  startLine: number | null;
  endLine: number | null;
  truncated: boolean;
}

export function readRowsForModel<T>(text: T): T;
export function readRowsForDisplay<T>(text: T): T;
export function readSourceWindow(text: unknown): ReadSourceWindow | null;
