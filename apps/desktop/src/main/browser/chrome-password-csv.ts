// Chrome's exported password file (chrome://password-manager/settings → Export passwords):
// RFC 4180 CSV with the header `name,url,username,password,note`. Written from the public format;
// every input bound below fails closed so a hostile or wrong file cannot exhaust memory.
import type { VaultImportEntry } from './credential-vault';

export const CSV_MAX_BYTES = 16 * 1024 * 1024;
export const CSV_MAX_ROWS = 100_000;
export const CSV_MAX_COLUMNS = 32;
export const CSV_MAX_FIELD_CHARS = 16 * 1024;

const REQUIRED_COLUMNS = ['url', 'username', 'password'] as const;
const QUOTE = 0x22;
const COMMA = 0x2c;
const LF = 0x0a;
const CR = 0x0d;
const BOM = 0xfeff;

export class PasswordCsvError extends Error {}

export interface ParsedPasswordCsv {
  entries: VaultImportEntry[];
  /** Data rows that could not become a login: the wrong number of columns, or no address, username or password. */
  malformed: number;
}

export function assertPasswordCsvSize(byteLength: number): void {
  if (byteLength > CSV_MAX_BYTES) throw new PasswordCsvError('The file is too large to be a Chrome password export.');
}

/** UTF-8 text of an export, refusing an oversized or non-UTF-8 file. */
export function decodePasswordCsv(bytes: Uint8Array): string {
  assertPasswordCsvSize(bytes.byteLength);
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    throw new PasswordCsvError('The file is not UTF-8 text.');
  }
}

/** Splits `text` into records in one pass. A quote may open a field only at its start, and
 *  once closed it must be followed by a comma or a line end. */
function* records(text: string): Generator<string[]> {
  let row: string[] = [];
  let field = '';
  let quoted = false;
  let fieldStart = true;
  let afterQuote = false;
  let rows = 0;
  const endField = () => {
    row.push(field);
    if (row.length > CSV_MAX_COLUMNS) throw new PasswordCsvError('The file has too many columns.');
    field = '';
    fieldStart = true;
    afterQuote = false;
  };
  const appendChar = (char: string) => {
    if (field.length >= CSV_MAX_FIELD_CHARS) throw new PasswordCsvError('The file has a field that is too long.');
    field += char;
  };
  let index = text.charCodeAt(0) === BOM ? 1 : 0;
  while (index < text.length) {
    const code = text.charCodeAt(index);
    if (quoted) {
      if (code !== QUOTE) {
        appendChar(text[index]);
      } else if (text.charCodeAt(index + 1) === QUOTE) {
        appendChar('"');
        index += 1;
      } else {
        quoted = false;
        afterQuote = true;
      }
      index += 1;
      continue;
    }
    if (code === COMMA) {
      endField();
    } else if (code === LF || code === CR) {
      if (code === CR && text.charCodeAt(index + 1) === LF) index += 1;
      endField();
      // A blank line is one empty field.
      if (row.length > 1 || row[0] !== '') {
        rows += 1;
        if (rows > CSV_MAX_ROWS + 1) throw new PasswordCsvError('The file has too many rows.');
        yield row;
      }
      row = [];
    } else if (afterQuote) {
      throw new PasswordCsvError('The file has text after a closing quote.');
    } else if (code === QUOTE) {
      if (!fieldStart) throw new PasswordCsvError('The file has a quote inside an unquoted field.');
      quoted = true;
      fieldStart = false;
    } else {
      appendChar(text[index]);
      fieldStart = false;
    }
    index += 1;
  }
  if (quoted) throw new PasswordCsvError('The file ends inside a quoted field.');
  if (field !== '' || row.length > 0 || afterQuote) {
    endField();
    yield row;
  }
}

function columnIndexes(header: string[]): { url: number; username: number; password: number; note: number } {
  const names = header.map((name) => name.trim().toLowerCase());
  const [url, username, password] = REQUIRED_COLUMNS.map((name) => names.indexOf(name));
  if (url < 0 || username < 0 || password < 0) {
    throw new PasswordCsvError(
      'This is not a Chrome password export: its header needs url, username and password columns.'
    );
  }
  return { url, username, password, note: names.indexOf('note') };
}

export function parsePasswordCsv(text: string): ParsedPasswordCsv {
  const entries: VaultImportEntry[] = [];
  let malformed = 0;
  let columns: ReturnType<typeof columnIndexes> | undefined;
  let width = 0;
  for (const row of records(text)) {
    if (!columns) {
      columns = columnIndexes(row);
      width = row.length;
      continue;
    }
    const url = row[columns.url]?.trim();
    const username = row[columns.username];
    const password = row[columns.password];
    if (row.length !== width || !url || !username || !password) {
      malformed += 1;
      continue;
    }
    const note = columns.note >= 0 ? row[columns.note] : '';
    entries.push({ url, username, password, ...(note ? { note } : {}) });
  }
  if (!columns) throw new PasswordCsvError('The file is empty.');
  return { entries, malformed };
}
