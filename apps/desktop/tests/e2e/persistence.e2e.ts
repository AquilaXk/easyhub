// Group `persistence`: quit and relaunch on the same profile. P1 sets its own state first (theme, language, auto-archive),
// so it needs no other group and can run on any shard.
//
// Scaffolded (test.fixme, pattern in the comment): P1. Needs a relaunch helper in fixtures/app.ts that closes the app
// and calls electron.launch again with the same profile environment; that helper does not exist yet.

import { test } from './fixtures/app';

test.describe.configure({ mode: 'serial' });

test.fixme('[P1] State survives quit and relaunch', async () => {
  // pattern: set localStorage theme and language, set sessionAutoArchiveDays 14 through window.easyhubDesktop;
  //   quit with window.easyhubDesktop.quit() and wait for the process to exit (app.process().exitCode);
  //   relaunch on the same user-data directory and env; expect the same theme, language and auto-archive value.
  // stubs: none. fixtures: none.
});
