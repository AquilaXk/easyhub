import { defineConfig } from '@playwright/test';

// Functional tests of the desktop app. One Electron launch per group file (tests/e2e/*.e2e.ts); rows inside a group run
// in order on that launch. See docs/e2e.md and scripts/e2e/matrix.mjs.
//
//   E2E_MODE=unpackaged  the checkout's built app (npm run build:fast) with the Electron of node_modules (default)
//   E2E_MODE=packaged    the packaged executable named by E2E_EXECUTABLE; it must ship the attach fuse on
//
// The spec files are named *.e2e.ts on purpose: the repository's test inventory treats *.test.* and *.spec.* files as
// Node-runner tests, and these are run by Playwright only.

const workers = Number.parseInt(process.env.E2E_WORKERS ?? '1', 10);

export default defineConfig({
  testDir: 'tests/e2e',
  testMatch: '**/*.e2e.ts',
  // Not the driver's output directory: Playwright empties this one at the start of every run.
  outputDir: 'test-results/pw',
  fullyParallel: false,
  workers: Number.isInteger(workers) && workers > 0 ? workers : 1,
  retries: 0,
  forbidOnly: Boolean(process.env.CI),
  timeout: 120_000,
  expect: { timeout: 20_000 },
  reporter: [['list']],
  use: {
    trace: 'retain-on-failure',
    // No video: electron.launch recordVideo breaks the first window's navigation (see fixtures/app.ts).
    screenshot: 'only-on-failure',
  },
});
