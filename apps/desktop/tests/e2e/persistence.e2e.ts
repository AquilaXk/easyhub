// Group `persistence`: quit and relaunch on the same profile. P1 sets its own state first (theme, language, auto-archive),
// so it needs no other group and can run on any shard.
//
// Migrated and verified: P1.

import { expect, test } from './fixtures/app';

test.describe.configure({ mode: 'serial' });

/** The slice of the preload bridge this group reads; the renderer's own types are not part of the test project. */
interface DesktopBridge {
  easyhubDesktop: {
    readSettings(): Promise<{ sessionAutoArchiveDays: number }>;
    setSessionRetention(key: 'sessionAutoArchiveDays', days: number): Promise<{ sessionAutoArchiveDays: number }>;
    quit(): Promise<void>;
  };
}

const THEME = 'white';
const LANGUAGE = 'ko';
const ARCHIVE_DAYS = 14;

test('[P1] State survives quit and relaunch', async ({ page, relaunch }) => {
  // The launch fixture seeded English and dark; move both away from the defaults through the storage keys Settings
  // writes, and set the retention choice through the same bridge call the Settings panel makes.
  await page.evaluate(
    ({ theme, language }) => {
      localStorage.setItem('easyhub.desktop-theme-preference', theme);
      localStorage.setItem('easyhub.desktop.ui-language.v1', language);
    },
    { theme: THEME, language: LANGUAGE }
  );
  const saved = await page.evaluate(async (days) => {
    const api = (window as unknown as DesktopBridge).easyhubDesktop;
    await api.setSessionRetention('sessionAutoArchiveDays', days);
    return api.readSettings();
  }, ARCHIVE_DAYS);
  expect(saved.sessionAutoArchiveDays).toBe(ARCHIVE_DAYS);

  // The helper quits through window.easyhubDesktop.quit(), waits for the process to exit, and starts a new app on the
  // same user-data directory and launch environment.
  const relaunched = await relaunch();
  const restored = await relaunched.page.evaluate(async () => {
    const api = (window as unknown as DesktopBridge).easyhubDesktop;
    const settings = await api.readSettings();
    return {
      theme: localStorage.getItem('easyhub.desktop-theme-preference'),
      language: localStorage.getItem('easyhub.desktop.ui-language.v1'),
      archiveDays: settings.sessionAutoArchiveDays,
    };
  });
  expect(restored).toEqual({ theme: THEME, language: LANGUAGE, archiveDays: ARCHIVE_DAYS });
  // The boot script reads the stored theme before first paint; white resolves to the light document theme.
  await expect
    .poll(() => relaunched.page.evaluate(() => document.documentElement.dataset.easyhubTheme ?? ''))
    .toBe('light');
});
