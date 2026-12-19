# Functional tests (Playwright)

The 27-row functional matrix drives the real desktop app through Playwright's Electron support: one temporary profile per
launch, the real renderer, the real core. It runs unpackaged (the checkout's built app, fast iteration on any OS) and
packaged (a built `EasyHub` executable, the release check on the platform it targets).

It is not part of `npm test`: the specs are named `*.e2e.ts`, which the Node test discovery does not match, so a fast or slow
lane never opens a window. The driver's own unit tests (`apps/desktop/scripts/e2e/*.test.mjs`) are ordinary fast-lane tests.

## Layout

| Path (under `apps/desktop`)       | Role                                                                                               |
| --------------------------------- | -------------------------------------------------------------------------------------------------- |
| `playwright.config.ts`            | Test directory, timeouts, one worker, output in `test-results/pw`                                  |
| `tests/e2e/*.e2e.ts`              | One spec file per group; one test per matrix row, titled `[ID] ...`                                |
| `tests/e2e/fixtures/app.ts`       | Launch fixture: profile, core, loopback fake provider, window, ready signal, trace chunk and failure screenshot |
| `tests/e2e/helpers/`              | Page helpers (`openRailView`, `waitForShell`) and the native dialog stub                           |
| `scripts/e2e/matrix.mjs`          | The 27 rows: group, state, tags, pattern, stubs, fixtures. The only list of what exists            |
| `scripts/e2e/fixtures.mjs`        | Git workspace, canned PDF/docx/png, loopback webhook receiver and page server                      |
| `scripts/e2e/profile.mjs`         | Profile and core staging, the launch recipe of each mode                                           |
| `scripts/e2e/driver.mjs`          | `--list`, `--dry-run`, `--check`, `--shard`, optional builds with content-hash checkpoints         |

`matrix.test.mjs` fails when a spec file and the matrix disagree: a row without a test, a test without a row, a different
title, or a `test.fixme` on a row marked `migrated` (and the reverse).

## Running

Prerequisites: Node `^22.19.0 || >=24`, `npm ci` at the root and in `apps/desktop`, a built app, the main-process native
module (`native/easyhub-main-native`) and a core binary. Playwright drives the Electron of `node_modules`;
`playwright install` is not needed. Browser rows such as BR1 load the native module for URL policy and redaction, so a
checkout without it fails before Playwright starts (the driver's `--dry-run` names the missing file).

```bash
# once, and after source changes
npm run build:fast --prefix apps/desktop
node apps/desktop/scripts/build-test-native.mjs
cargo build --locked --manifest-path native/core/Cargo.toml -p easyhub-cli --bin easyhubd --features dev-controls

cd apps/desktop
npx playwright test --list                      # 27 rows
npx playwright test tests/e2e/shell.e2e.ts      # one group
npx playwright test --grep "\[E1\]"             # one row
node scripts/e2e/driver.mjs --list              # id, group, state, tags, title
node scripts/e2e/driver.mjs --dry-run           # resolve and validate, print the commands, start nothing
node scripts/e2e/driver.mjs --check B1 --check E1
node scripts/e2e/driver.mjs --build             # build app, native module and core first, skipping unchanged desktop/core steps
node scripts/e2e/driver.mjs --shard 1/3         # whole groups only
```

| Variable          | Meaning                                                                                                   |
| ----------------- | --------------------------------------------------------------------------------------------------------- |
| `E2E_MODE`        | `unpackaged` (default) or `packaged`                                                                      |
| `E2E_EXECUTABLE`  | The packaged executable; required in `packaged` mode                                                      |
| `E2E_CORE_BIN`    | The `easyhubd` to stage into the profile in `unpackaged` mode; default `native/core/target/debug/easyhubd` |
| `E2E_WORKERS`     | Playwright workers, default 1. Only whole spec files run in parallel, each with its own profile          |
| `E2E_NO_RESUME`   | `1` makes the driver rebuild even when a step's inputs are unchanged                                      |

The driver exits 0 only when every selected migrated row passed and no row failed. A run with zero passes is a failure, and
so is a selected row the report does not mention.

Every launch uses a fresh temporary profile (`EASYHUB_DESKTOP_USER_DATA`, `EASYHUB_DATA_DIR` and the other stores inside
it) with onboarding done and the relay off. The real `~/.easyhub` is never read or written. The profile directory is removed
when the group ends.

### Evidence

- `test-results/pw/<test>/` holds `failure.png` and `trace.zip` (screenshots and DOM snapshots) of every failed test;
  open a trace with `npx playwright show-trace <trace.zip>`.
- A driver run also writes `test-results/e2e/driver.log` (secrets redacted), `report.json`, and `e2e-done.txt` or
  `e2e-failed.txt`.
- There is no video. Playwright's video recording on `electron.launch` leaves the first window on `about:blank` and
  `domcontentloaded` never fires (checked on macOS with recording switched on and off: on hangs, off works), so the launch
  fixture does not enable it. Traces and failure screenshots replace it.

## The matrix

Rows run in order inside a group, on one launch, because later rows reuse the state of earlier ones. `migrated` rows are
complete tests; `scaffold` rows are `test.fixme` entries whose comment states the pattern, the stubs and the fixtures the
migration needs.

| Group          | Rows                                | State                                                                                  |
| -------------- | ----------------------------------- | -------------------------------------------------------------------------------------- |
| `shell`        | B1, W1, A1, W2, W3, W4, SET1        | all migrated                                                                           |
| `sessions`     | S1, S2, S3, C1, GS1                 | all migrated; each uses the loopback fake provider                                     |
| `bots`         | SW1, SW2, SW3, SCH1                 | all migrated; later rows reuse the bots of earlier ones                                |
| `workspace`    | E1, T1, G1, GH1, O1                 | E1, T1, G1, GH1, O1 migrated; all use the git workspace fixture                        |
| `integrations` | WH1, R1, BR1, CT1, IMG1             | all migrated; CT1 is tagged `os-surface`                                               |
| `persistence`  | P1                                  | migrated; quits and relaunches on the same profile                                     |

Tags: `model` needs a model provider (never a real account: the fake provider answers on loopback). `os-surface` means the
real OS picker or another program's window is the point; the renderer side is asserted, the OS side stays on a manual
checklist.

Native dialogs cannot be reached from the renderer. A row that opens one replaces the dialog method in the main process
before the click (`tests/e2e/helpers/dialogs.ts`); E1 does this for the folder chooser of "Add project".

Adding a row: add it to `matrix.mjs`, add its `test` or `test.fixme` to the group's spec file with the same title, run
`node --test scripts/e2e/matrix.test.mjs`.

## Linux

The specs use no platform-specific selector or key, so they are meant to run on Linux too; that has not been run yet. There is no display on a server, so the app needs a virtual one, and the Electron runtime
needs its system libraries:

```bash
sudo npx playwright install-deps          # system libraries of the Chromium family (apt packages)
xvfb-run -a --server-args="-screen 0 1280x1024x24" npx playwright test
```

`xvfb-run` comes from the `xvfb` package. On a machine with a desktop session no virtual display is needed. The Linux
packaged mode needs a package built with the attach fuse on (next section).

## Packaged mode

A packaged build is only drivable when its `enableNodeCliInspectArguments` fuse is on, because Playwright attaches to the main
process through it. The release build ships with it off, so the planning step reads the fuse of the executable and refuses
a build that has it off (`--dry-run` shows the problem before anything starts). Build the test flavour with the fuse
switched on through the builder's config override. The flavour is for test machines only, never for release.

### Windows (run on the PC)

This is the part of the matrix that cannot be verified on macOS or Linux. Run it in PowerShell. Nothing here is done by the
repository's CI.

```powershell
# 1. Checkout. Use a fresh folder; the build writes into it.
cd C:\temp
git clone https://github.com/AquilaXk/easyhub.git easyhub-e2e
cd easyhub-e2e
git fetch origin
git checkout <commit of the change under test>

# 2. Dependencies (Node ^22.19.0 || >=24, Rust from rust-toolchain.toml, Git on PATH)
npm ci
npm ci --prefix apps/desktop

# 3. Core and app, then the test flavour of the package (unpacked folder, fuse on). The order follows build:win.
cargo build --release --locked --manifest-path native/core/Cargo.toml -p easyhub-cli -p easyhub-askpass
cd apps\desktop
npm run build
npm run prepare:runtime -- --platform=win32 --arch=x64
node scripts/stage-core.mjs --binary=..\..\native\core\target\release\easyhubd.exe
npm run brand:win
npx electron-builder --win --dir --x64 --publish never "-c.electronFuses.enableNodeCliInspectArguments=true"

# 4. Check before running: resolves the executable, reads its fuse, prints the commands, starts nothing
$env:E2E_MODE = "packaged"
$env:E2E_EXECUTABLE = "$PWD\dist\win-unpacked\EasyHub.exe"
node scripts/e2e/driver.mjs --dry-run

# 5. Run
node scripts/e2e/driver.mjs
```

Expected: the dry run ends with `dry run: ok`; the run lists `B1`, `A1`, `S1`, `S2`, `S3`, `W1`, `W2`, `W3`, `W4`,
`C1`, `SW1`, `SW2`, `SW3`, `E1`, `T1`, `G1`, `GH1`, `GS1`, `SCH1`, `WH1`, `R1`, `BR1`, `CT1`, `IMG1`, `O1`,
`SET1` and `P1` as `pass`, prints `pass=27 fail=0 skipped=0 total=27`, and exits 0.

Evidence to bring back, all under `C:\temp\easyhub-e2e\apps\desktop\test-results\`:

- `e2e\driver.log`, `e2e\report.json`, `e2e\e2e-done.txt` (or `e2e\e2e-failed.txt` with the failed step)
- `pw\<test folder>\failure.png` and `trace.zip` of any failed row

If `--dry-run` reports that the fuse is off, the override in step 3 did not reach the executable; do not run without it, the
launch would wait until its timeout. The `-c` override, the `--dir` packaging and the staging of the core with `--binary`
are the documented local routes of the build scripts, but they have not been run on Windows by the author of this document.

## Not covered yet

- There are no scaffold rows left; every row of the 27 is a migrated test.
- The launch fixture starts `scripts/fake-openai-compat-server.mjs` on a free loopback port and registers it as a keyless
  custom provider (also flagged for image generation, with `media: {}`); the `sessions`, `bots` and `integrations`
  groups use it, and `IMG1` generates through its Images routes, which return a canned PNG.
- `os-surface` rows (CT1, the Office viewer half of O1) assert the renderer side only.
