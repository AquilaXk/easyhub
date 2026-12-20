# Development, configuration, and testing

## Data and configuration

EasyHub uses `~/.easyhub` as its home root and `~/.easyhub/data` for runtime data
by default.

```bash
EASYHUB_HOME=/path/to/home easyhub
EASYHUB_DATA_DIR=/path/to/data easyhub
```

File-editing locks are shared across profiles of the same OS user on one
host. They live in `%LOCALAPPDATA%\easyhub\locks` on Windows (falling back to
`%USERPROFILE%\AppData\Local\easyhub\locks` when `LOCALAPPDATA` is unset), and
`~/.easyhub/locks` on macOS/Linux. Their location does not follow `EASYHUB_HOME`,
`EASYHUB_DATA_DIR`, `EASYHUB_RUNTIME_ROOT`, or temporary-directory overrides.
No lockfile is created beside the target, avoiding MYBOX's restrictions on
dot-prefixed sibling files. Profiles retain separate settings, sign-ins and
sessions, while edits to the same file coordinate through the shared lock.

After upgrading from profile-local file locks, restart all EasyHub processes
that edit the same files. Older processes use a different lock location and
cannot coordinate with the shared namespace. These locks do not coordinate
edits between different machines syncing the same folder.

User-data backups keep the newest 40 completed snapshots per data directory.
A snapshot is completed once its `backup.json` manifest is published, and
schedule-, webhook- or workflow-only snapshots count too. If copying or
publishing fails, EasyHub removes only the directory that call reserved and
rethrows the original error. Once the manifest is published, a later pruning or
reporting error never rolls the backup back. Incomplete directories left by a
crash or a failed cleanup are neither counted nor pruned, so they can
accumulate and take disk space beyond the 40 completed backups.

Useful environment variables:

- `EASYHUB_DISABLE_MODEL_PREFETCH=1` — disable provider model prefetch.
- `EASYHUB_MODE=ship|dev` — select shipping or development diagnostics.
- `EASYHUB_DIAGNOSTICS=1` — force diagnostic trace and log output.

## Core technology

| Layer                | Stack                                                                                           |
| -------------------- | ----------------------------------------------------------------------------------------------- |
| Shared agent runtime | Rust core (`easyhubd`), shared by headless exec and Desktop                                      |
| Desktop workspace    | Electron, React, TypeScript, Monaco, and xterm.js                                               |
| Native code tools    | Rust, tree-sitter, and embedded ast-grep for parsing, structural queries, and rule-based checks |
| Browser automation   | Chromium and the Chrome DevTools Protocol (CDP)                                                 |
| Long-term memory     | Managed local PostgreSQL with pgvector and full-text search                                     |
| Documents            | Portable OOXML and PDF tooling, plus Microsoft Office automation on Windows                     |

These components serve different roles: native tools analyze code, database
retrieval keeps historical context selective, and provider-specific caching
reduces repeated model processing. See [Context efficiency](context-efficiency.md)
for how they work with prompt management and compaction.

## Development

Requirements:

- Node.js `^22.19.0 || >=24.0.0` (declared in every package's `engines.node`)
- Rust toolchain pinned in [`rust-toolchain.toml`](../rust-toolchain.toml) (`1.99.1`, with `clippy` and `rustfmt`) and `cargo-nextest` (`cargo install cargo-nextest`; CI uses `0.9.151`)
- Bun (`1.4.4`) when working on `docs-site/`

Install all npm package dependencies from the repository root:

```bash
npm run setup                  # parallel npm ci (via scripts/worktree-setup.mjs) across root, apps/desktop, packages/protocol-client, apps/mobile, apps/relay
# Opt-in fast git worktree bootstrap (links matching node_modules + copies fresh libeasyhub_main_native):
node scripts/worktree-setup.mjs --link
# For the documentation site (managed with Bun):
cd docs-site && bun install --frozen-lockfile
```

`npm run setup` runs `scripts/worktree-setup.mjs`, which invokes
`npm ci --prefer-offline --no-audit --no-fund` in parallel with
`ONNXRUNTIME_NODE_INSTALL=skip` (unless `ONNXRUNTIME_NODE_INSTALL` is already
set). In a secondary git worktree, passing `--link` (auto-detects the primary
checkout via `git worktree list`) or `--link-from <base-checkout>` links
`node_modules` for each package whose `package-lock.json` hash matches, falls
back to parallel `npm ci` when a lockfile differs, and copies a fresh
`libeasyhub_main_native` release library when its Rust source hashes match.

Common root developer commands:

```bash
npm test                        # discovered root fast-lane tests
npm test -- --changed           # fast-lane tests reached by local edits
npm test -- src/runtime/office  # narrow to one path
npm run test:slow               # *.slow.test.mjs
npm run test:relay              # apps/relay test suite
npm run test:mobile             # apps/mobile shell typecheck, unit tests, native config check
npm run docs:check              # docs-site astro check, unit tests, build, and link verification
npm run typecheck               # packages, apps/desktop, and apps/mobile TypeScript checks
npm run typecheck:packages      # packages/protocol-client, packages/protocol, packages/workflows
npm run lint                    # Biome lint check (full repo)
npm run lint:changed            # Biome lint + format check on changed files (matches CI)
npm run format:check            # Biome formatting check (full repo)
npm run format                  # Biome format in place
npm run check:generated         # generated-code and drift checks (method args, brand assets, i18n, client inputs, core-src)
npm run check:rustfmt           # CI-parity cargo fmt --all -- --check across all 9 Rust workspaces
npm run lint:rust               # CI-parity core-lint (clippy-dispatch.rs + clippy-graph.mjs)
npm run gate:local              # local pre-push check mirroring release-gate Node/desktop lanes + skip parity
```

Formatting ownership: Biome (`biome.json`) covers JavaScript, TypeScript, JSON,
CSS, and YAML via the npm scripts above and CI; `rustfmt` (`npm run check:rustfmt`)
covers Rust; and the root `dprint.json` (Markdown) and `.taplo.toml` (TOML)
configs are owned by EasyHub's built-in `tidy` tool (see
[Code tidy](code-tidy.md)) rather than npm scripts or CI.

For desktop development, run `npm run setup` above, then:

```bash
cd apps/desktop
npm run dev
```

Desktop development runs in an isolated dev profile, including its own data,
daemon and tool connections. It never reads or changes the installed app's
settings, sign-ins or sessions. `npm run dev` keeps one profile
(`%LOCALAPPDATA%\easyhub-dev\default` on Windows, `~/.easyhub-dev/default`
elsewhere), so settings, sign-ins and sessions made in the dev app survive
restarts; select another kept profile with `npm run dev -- --profile <name>`.
`npm run dev:fresh` starts from an empty throwaway profile, retained in the
system temporary directory for diagnosis. CDP uses port `9342`; if it is
occupied, reuse the running dev app or choose another port with
`npm run dev -- --port 9343`.
On Windows, `npm run e2e:direct` and `npm run e2e:direct:source` also use isolated
profiles and port `9342` (override with `-- -Port 9343`).

Both root and `apps/desktop` discover `*.test.mjs` and `*-test.mjs` under their
`src/` and `scripts/` directories. Fast, slow, and live tests run in separate
lanes; live checks need their corresponding built artifacts or services. See
[testing practices](testing.md) for details.

### Local Rust edit-compile-debug workflow

#### Toolchain `PATH` precedence (`rustup` vs Homebrew `rustc`)

Always run Cargo and `rustc` through `rustup`'s shims so builds honor the
channel pinned in [`rust-toolchain.toml`](../rust-toolchain.toml) (`1.99.1`).
If Homebrew's standalone `rust` formula is installed alongside `rustup`,
`/opt/homebrew/bin/rustc` can shadow `rustup` and compile with an unpinned
toolchain version without warning. Put `rustup`'s shim directory ahead of
`/opt/homebrew/bin` in your shell profile:

```bash
# Homebrew rustup (macOS Apple Silicon; use /usr/local/opt/rustup/bin on Intel)
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
# Official rustup installer (macOS/Linux)
export PATH="$HOME/.cargo/bin:$PATH"

which rustc && rustc -V   # should resolve via rustup and print 1.99.1
```

#### Incremental builds, debug info, and fast linkers

`native/core/Cargo.toml` sets `[profile.dev]` to `debug = false` and
`incremental = false` so parallel CI and shared-machine builds stay within disk
budgets and link quickly. During local Rust iteration you can opt into
incremental builds and line-table backtraces without editing tracked manifests
or inflating CI artifacts:

```bash
# POSIX (bash/zsh) — per command or exported in your shell
export CARGO_PROFILE_DEV_INCREMENTAL=true
export CARGO_PROFILE_DEV_DEBUG=line-tables-only

cargo nextest run --manifest-path native/core/Cargo.toml --profile agent -p <crate>
```

```powershell
# PowerShell
$env:CARGO_PROFILE_DEV_INCREMENTAL = "true"
$env:CARGO_PROFILE_DEV_DEBUG = "line-tables-only"
cargo nextest run --manifest-path native/core/Cargo.toml --profile agent -p <crate>
```

To keep those defaults across local Cargo invocations without touching the
repository, add them to your user-level `~/.cargo/config.toml` (do not modify
the tracked `native/core/.cargo/config.toml` or commit a root
`.cargo/config.toml`):

```toml
[profile.dev]
incremental = true
debug = "line-tables-only"
```

For faster linking of large workspace test and daemon binaries:

- **Windows (`x86_64-pc-windows-msvc`):** `native/core/.cargo/config.toml`
  already selects `rust-lld` automatically.
- **macOS:** Apple's default `ld-prime` linker is already fast and requires no
  extra configuration.
- **Linux (`x86_64-unknown-linux-gnu` / `aarch64-unknown-linux-gnu`):** install
  `mold` or `lld` (`clang` + `lld` / `mold`) and enable it in your user-level
  `~/.cargo/config.toml` so tracked manifests stay portable:

```toml
[target.x86_64-unknown-linux-gnu]
linker = "clang"
rustflags = ["-C", "link-arg=-fuse-ld=mold"]   # or -fuse-ld=lld
```

When working across multiple git worktrees, point `CARGO_TARGET_DIR` at one
shared directory outside any checkout so worktrees reuse compiled third-party
dependencies instead of duplicating `target/` per worktree (Cargo coordinates
concurrent access with its build lock):

```bash
# POSIX (bash/zsh)
export CARGO_TARGET_DIR="$HOME/.cache/easyhub-cargo-target"
```

```powershell
# PowerShell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\easyhub-cargo-target"
```

`apps/desktop/scripts/build-test-native.mjs` honors `CARGO_TARGET_DIR`
automatically, and `scripts/worktree-setup.mjs --link` skips copying
`libeasyhub_main_native` when `CARGO_TARGET_DIR` is already shared.

Full Rust workspace lint, format, and test commands (matching CI):

```bash
npm run check:rustfmt                                                   # cargo fmt --all -- --check across all 8 native/*/Cargo.lock workspaces + scripts/rust-core/tree-helper
npm run lint:rust                                                       # CI-parity core-lint (scripts/ci/clippy-dispatch.rs + scripts/ci/clippy-graph.mjs)
cargo nextest run --profile agent --manifest-path native/core/Cargo.toml   # fast local default (skips heavy migration matrices)
cargo nextest run --profile ci --manifest-path native/core/Cargo.toml      # full CI profile (no retries)
```

Use `npm run check:rustfmt` and `npm run lint:rust` rather than bare
`cargo fmt --check` or `cargo clippy --workspace --all-targets -- -D warnings`:
`check:rustfmt` includes `--all`, the 7 standalone `native/easyhub-*` crates,
and `scripts/rust-core/tree-helper`, while `lint:rust` reproduces CI's
`core-lint` pass (`clippy-driver` on `easyhub-app-server-daemon` and its
workspace dependency libraries/build scripts, plain `rustc` on the remaining
targets). Pass `-- --write` to `npm run check:rustfmt` to format all 9 Rust
workspaces in place, or forward Cargo flags (such as `-- -j 4`) to
`npm run lint:rust`.

### Platform-specific scripts

- **VPS / fast remote deploy (`npm run deploy:vps`, `npm run deploy:fast`):**
  Both wrap `scripts/deploy-remote.ps1` via `scripts/run-pwsh.mjs --windows-only`
  and run on Windows only with PowerShell 7 (`pwsh`) on `PATH` (the script uses
  Windows paths, `pwsh.exe`, and `apps/desktop/scripts/dev-update-windows.ps1`).
  On macOS, update a local desktop build with
  `npm run update:dev:mac --prefix apps/desktop` (`update:dev:mac:plan` for a
  dry run).
- **Windows desktop scripts (`npm run deploy:local`, `apps/desktop`):**
  Root `deploy:local` and `apps/desktop` scripts `e2e:direct`,
  `e2e:direct:source`, `update:dev*` (non-mac variants), and `acceptance:win`
  route through `scripts/run-pwsh.mjs --windows-only`. On macOS and Linux they
  fail closed with an actionable platform message (pointing to
  `npm run update:dev:mac --prefix apps/desktop` for update commands) rather
  than failing with `powershell: command not found`.
- **Android APK builds (`apps/mobile`):** `npm run apk:debug --prefix apps/mobile`
  and `npm run apk:release --prefix apps/mobile` run through
  `apps/mobile/scripts/run-gradlew.mjs`, which launches `.\gradlew.bat` on
  Windows and `./gradlew` (or `sh ./gradlew`) on macOS and Linux.

Main directories:

```text
src/                 skills, workflows, agents, rules, and the extension host
bin/                 published `easyhub` and `easyhub-runtime` CLI launchers
packages/            shared TypeScript packages (`protocol`, `protocol-client`, `workflows`)
apps/desktop/        Electron desktop app (main, preload, React renderer)
apps/mobile/         Capacitor mobile shell (iOS + Android)
apps/relay/          remote web app and relay server
apps/easyhubd-npm/   npm platform launcher package for `easyhubd`
docs-site/           Astro Starlight documentation site (Bun)
native/              Rust core workspace (`native/core`) and standalone native crates
scripts/             tests, diagnostics, benchmarks, CI wiring, and build scripts
benchmarks/          reproducible benchmark harnesses, results, and raw artifacts
```

## macOS signing and notarization

Release builds sign the macOS app with a Developer ID certificate and notarize
it when all five repository secrets below are set. With none of them the app is
packaged unsigned; a partial set fails the macOS job rather than shipping a
signed but un-notarized app.

| Secret                       | Value                                                      |
| ---------------------------- | ---------------------------------------------------------- |
| `MAC_CERTIFICATE_P12_BASE64` | Base64 of the exported Developer ID Application `.p12`     |
| `MAC_CERTIFICATE_PASSWORD`   | Password of that `.p12`                                    |
| `APPLE_API_KEY_P8`           | Contents of the App Store Connect API key (`AuthKey_*.p8`) |
| `APPLE_API_KEY_ID`           | Key ID of that API key                                     |
| `APPLE_API_ISSUER`           | Issuer ID of the App Store Connect team                    |

The hardened-runtime entitlements live in
`apps/desktop/build/entitlements.mac.plist`.

## Windows signing

Release builds sign the Windows installer and the secure-desktop helper with
Artifact Signing when all eight repository secrets below are set. With none of
them the installer is packaged unsigned and the verification step is skipped; a
partial set fails the Windows job instead of shipping an unsigned or mis-pinned
installer.

| Secret                              | Value                                                                     |
| ----------------------------------- | ------------------------------------------------------------------------- |
| `AZURE_TENANT_ID`                   | Entra tenant ID                                                           |
| `AZURE_CLIENT_ID`                   | Service-principal application (client) ID                                 |
| `AZURE_CLIENT_SECRET`               | Service-principal client secret                                           |
| `AZURE_SIGNING_ENDPOINT`            | Artifact Signing account endpoint                                         |
| `AZURE_SIGNING_ACCOUNT_NAME`        | Artifact Signing account name                                             |
| `AZURE_SIGNING_CERTIFICATE_PROFILE` | Certificate profile name                                                  |
| `WINDOWS_SIGNER_SUBJECT`            | The profile certificate's subject DN, as printed by the signer check      |
| `WINDOWS_SIGNER_EKU`                | The profile certificate's `1.3.6.1.4.1.311.97.<profile>` EKU OID          |

`WINDOWS_SIGNER_SUBJECT` and `WINDOWS_SIGNER_EKU` are compiled into the
secure-desktop helper as its release signer pin
(`EASYHUB_SECURE_DESKTOP_SIGNER_SUBJECT` / `_EKU`); the verification step checks
every packaged executable for a valid signature and runs the helper's pinned
`verify-image` check. Do not set placeholder values.

## Optional publish targets

Deploy publishes the GitHub Release (desktop packages and the runtime, graph and
voice assets) with no extra secrets. The secrets below are all optional;
without them the run logs a `::notice::` and skips the target, and the release
still completes.

- `NPM_TOKEN` publishes the `easyhub` npm package. Without it the post-release
  npm check is skipped too.
- `RELAY_SSH_KEY` and `RELAY_KNOWN_HOSTS` stage and deploy the production relay.
  Both are needed. Without them the post-release `/app` check is skipped too.
- `EASYHUB_GOOGLE_OAUTH_CLIENT_ID` and `EASYHUB_GOOGLE_OAUTH_CLIENT_SECRET` embed
  EasyHub's Google sign-in client into the builds. Set both or neither. Without
  them the builds have no embedded client, and the Google connectors need the
  user's own OAuth client.

A release rehearsal publishes and deploys nothing either way.
