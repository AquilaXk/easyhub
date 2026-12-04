/** Windows resolves notification branding through the shortcut's AUMID.
 * Sharing the installed ID with electron.exe lets a probe replace EasyHub's
 * sender name/icon in the shell cache, even with an isolated userData path. */
const IDENTITIES = {
  installed: { appId: 'io.easyhub.desktop', name: 'EasyHub' },
  development: { appId: 'io.easyhub.desktop.dev', name: 'EasyHub Dev' },
  probe: { appId: 'io.easyhub.desktop.notification-probe', name: 'EasyHub Notification Test' },
} as const;

export function desktopIdentity(edition: keyof typeof IDENTITIES) {
  return IDENTITIES[edition];
}
