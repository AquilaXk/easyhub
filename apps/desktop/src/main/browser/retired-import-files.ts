import { rm } from 'node:fs/promises';
import { join } from 'node:path';

/** What earlier versions wrote for the cookie import (the sealed cookie backups, the saved Chrome key and the
 *  automatic import's records); that import is gone and nothing reads these. */
export const RETIRED_COOKIE_IMPORT_FILES = [
  'browser-import-backups',
  'browser-app-bound-key.bin',
  'browser-cookie-auto-import.json',
  'browser-cookie-sign-out-scopes.json',
] as const;

/** Removes the retired files from the app data folder, once per start. Idempotent, and a failure only leaves a
 *  file for the next start: it never reaches the boot, and the password vault and history are not touched. */
export async function removeRetiredCookieImportFiles(userDataDirectory: string): Promise<void> {
  await Promise.all(
    RETIRED_COOKIE_IMPORT_FILES.map((name) =>
      rm(join(userDataDirectory, name), { recursive: true, force: true }).catch(() => undefined)
    )
  );
}
