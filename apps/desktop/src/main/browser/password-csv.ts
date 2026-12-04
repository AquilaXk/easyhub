// Password-manager CSV exports: Chrome (also Edge and Brave: chrome://password-manager/settings → Export
// passwords, header `name,url,username,password,note`), Firefox, Bitwarden, 1Password and LastPass.
// RFC 4180 CSV written from each tool's public export format; the format is told apart by its header
// alone, never by the file name, and every input bound below fails closed so a hostile or wrong file
// cannot exhaust memory.
import type { VaultImportEntry } from './credential-vault';

export const CSV_MAX_BYTES = 16 * 1024 * 1024;
export const CSV_MAX_ROWS = 100_000;
export const CSV_MAX_COLUMNS = 32;
export const CSV_MAX_FIELD_CHARS = 16 * 1024;

const QUOTE = 0x22;
const COMMA = 0x2c;
const LF = 0x0a;
const CR = 0x0d;
const BOM = 0xfeff;

export class PasswordCsvError extends Error {}

export function assertPasswordCsvSize(byteLength: number): void {
  if (byteLength > CSV_MAX_BYTES) throw new PasswordCsvError('The file is too large to be a password export.');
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

export type PasswordCsvFormat = 'chrome' | 'firefox' | 'bitwarden' | '1password' | 'lastpass';

interface PasswordCsvColumns {
  format: PasswordCsvFormat;
  url: number;
  username: number;
  password: number;
  note: number;
  totp: number;
  /** Bitwarden also exports cards, notes and identities: only rows of this type are logins. */
  type: number;
}

const NOT_RECOGNIZED =
  'This file is not a password export EasyHub reads. Use a Chrome, Edge, Brave, Firefox, Bitwarden, 1Password or LastPass export.';

/** Which tool wrote the file, from its header row, and where each login field sits. */
export function detectPasswordCsvColumns(header: readonly string[]): PasswordCsvColumns {
  const names = header.map((name) => name.trim().toLowerCase());
  const at = (...candidates: string[]): number => {
    for (const candidate of candidates) {
      const index = names.indexOf(candidate);
      if (index >= 0) return index;
    }
    return -1;
  };
  const columns = (
    format: PasswordCsvFormat,
    url: number,
    username: number,
    password: number,
    rest: Partial<PasswordCsvColumns> = {}
  ) => {
    if (url < 0 || username < 0 || password < 0) throw new PasswordCsvError(NOT_RECOGNIZED);
    return { format, url, username, password, note: -1, totp: -1, type: -1, ...rest };
  };
  if (at('login_uri') >= 0 && at('login_username') >= 0 && at('login_password') >= 0) {
    return columns('bitwarden', at('login_uri'), at('login_username'), at('login_password'), {
      note: at('notes'),
      totp: at('login_totp'),
      type: at('type'),
    });
  }
  const url = at('url', 'website');
  const username = at('username');
  const password = at('password');
  if (at('title') >= 0)
    return columns('1password', url, username, password, { note: at('notes'), totp: at('otpauth') });
  if (at('extra') >= 0 || at('grouping') >= 0) {
    return columns('lastpass', url, username, password, { note: at('extra'), totp: at('totp') });
  }
  if (['httprealm', 'formactionorigin', 'guid', 'timecreated'].some((name) => names.includes(name))) {
    return columns('firefox', url, username, password);
  }
  if (at('name') >= 0 || at('note') >= 0) return columns('chrome', url, username, password, { note: at('note') });
  throw new PasswordCsvError(NOT_RECOGNIZED);
}

/** The first record of `text`, which may stop mid-file; undefined when it has none. */
function firstRecord(text: string): string[] | undefined {
  try {
    return records(text).next().value;
  } catch {
    return undefined;
  }
}

/** The format named by a file's first bytes: used to accept a download as a password export. */
export function sniffPasswordCsvFormat(head: Uint8Array): PasswordCsvFormat | undefined {
  const header = firstRecord(new TextDecoder('utf-8').decode(head));
  if (!header) return undefined;
  try {
    return detectPasswordCsvColumns(header).format;
  } catch {
    return undefined;
  }
}

const SCHEME = /^[a-z][a-z0-9+.-]*:/i;

/** 1Password and LastPass often save a bare host (`example.com`); the vault keeps HTTPS addresses. */
function loginAddress(value: string): string {
  const url = value.trim().split(/\r?\n/, 1)[0].trim();
  return url && !SCHEME.test(url) ? `https://${url}` : url;
}

export interface ParsedPasswordCsv {
  entries: VaultImportEntry[];
  /** Data rows that could not become a login: the wrong number of columns, or no address, username or password. */
  malformed: number;
  format: PasswordCsvFormat;
}

export function parsePasswordCsv(text: string): ParsedPasswordCsv {
  const entries: VaultImportEntry[] = [];
  let malformed = 0;
  let columns: PasswordCsvColumns | undefined;
  let width = 0;
  for (const row of records(text)) {
    if (!columns) {
      columns = detectPasswordCsvColumns(row);
      width = row.length;
      continue;
    }
    if (row.length !== width) {
      malformed += 1;
      continue;
    }
    if (columns.type >= 0 && row[columns.type]?.trim().toLowerCase() !== 'login') continue;
    const url = loginAddress(row[columns.url] ?? '');
    const username = row[columns.username];
    const password = row[columns.password];
    if (!url || !username || !password) {
      malformed += 1;
      continue;
    }
    const note = columns.note >= 0 ? row[columns.note] : '';
    const totpSecret = columns.totp >= 0 ? row[columns.totp]?.trim() : '';
    entries.push({
      url,
      username,
      password,
      ...(note ? { note } : {}),
      ...(totpSecret ? { totpSecret } : {}),
    });
  }
  if (!columns) throw new PasswordCsvError('The file is empty.');
  return { entries, malformed, format: columns.format };
}
