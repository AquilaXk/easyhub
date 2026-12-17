// Native dialogs cannot be driven from the renderer, so a row that reaches one replaces the dialog method in the main
// process before the click. Playwright hands `evaluate` the `electron` module; the app looks `dialog.showOpenDialog` up
// at call time, so assigning the property is enough. The returned function puts the original back.

import type { ElectronApplication } from '@playwright/test';

/** `dialog.showOpenDialog` answers with `filePaths` (or a cancel when the list is empty) until the returned restore runs. */
export async function stubOpenDialog(app: ElectronApplication, filePaths: readonly string[]): Promise<() => Promise<void>> {
  await app.evaluate(({ dialog }, paths) => {
    const holder = globalThis as unknown as { __e2eOpenDialog?: typeof dialog.showOpenDialog };
    holder.__e2eOpenDialog ??= dialog.showOpenDialog;
    dialog.showOpenDialog = (async () => ({ canceled: paths.length === 0, filePaths: [...paths] })) as typeof dialog.showOpenDialog;
  }, filePaths);
  return () =>
    app.evaluate(({ dialog }) => {
      const holder = globalThis as unknown as { __e2eOpenDialog?: typeof dialog.showOpenDialog };
      if (holder.__e2eOpenDialog) dialog.showOpenDialog = holder.__e2eOpenDialog;
      delete holder.__e2eOpenDialog;
    });
}
