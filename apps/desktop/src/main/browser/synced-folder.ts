// Whether a folder is kept in a cloud sync: a password export left there is copied off this PC before anyone deletes it.
const SYNC_SEGMENT = /^(onedrive|dropbox|google ?drive|icloud ?drive)\b/i;
const SYNC_ENV_ROOTS = ['OneDrive', 'OneDriveConsumer', 'OneDriveCommercial'] as const;
const SYNC_PATH_PARTS = ['/library/mobile documents/', '/library/cloudstorage/'];

const normalized = (path: string): string => `${path.replaceAll('\\', '/').replace(/\/+$/, '')}/`.toLowerCase();

export function isSyncedFolder(directory: string, env: NodeJS.ProcessEnv = process.env): boolean {
  const path = normalized(directory);
  if (SYNC_PATH_PARTS.some((part) => path.includes(part))) return true;
  if (path.split('/').some((segment) => SYNC_SEGMENT.test(segment))) return true;
  return SYNC_ENV_ROOTS.some((name) => {
    const root = env[name];
    return Boolean(root) && path.startsWith(normalized(String(root)));
  });
}
