# Contributing to EasyHub

EasyHub is a one-person project, and outside pull requests are welcome. Bug
reports, reproductions, and root-cause analysis are as valuable as code.
Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Issues and pull requests

- Search [open and closed issues](https://github.com/AquilaXk/easyhub/issues?q=is%3Aissue)
  and [pull requests](https://github.com/AquilaXk/easyhub/pulls?q=is%3Apr) first.
  If one already covers your problem, add what you know there.
- For a larger feature, open an issue first so the direction is agreed before
  you write code.
- Mention the issue in the pull request description (`Fixes #123`) when there
  is one. Nothing checks this automatically.

## What gets merged

- **One problem per pull request.** Unrelated fixes, refactors, and formatting
  go in separate pull requests.
- **A test that fails before your change and passes after it.** If a test is
  genuinely impossible, explain how you verified the change.
- **The smallest change that fixes the problem.** Extra abstraction, defensive
  branches for cases nobody hits, and broad rewrites are not merged.

## AI-assisted work

Using AI tools is fine, but you are responsible for the final code:
understand the direction and logic of your change well enough to explain it,
and run it yourself before opening the pull request. Write the issue and the
pull request description briefly, in your own words.

## Developer onboarding checklist

See [docs/development.md](docs/development.md) for full configuration and
environment details, and [docs/testing.md](docs/testing.md) for test lanes and
release coverage rules.

1. **Check toolchains.**
   - Node.js `^22.19.0 || >=24.0.0` (matched across every package's `engines.node`).
   - Rust via `rustup`: the repo root [`rust-toolchain.toml`](rust-toolchain.toml)
     pins channel `1.99.1` with `clippy` and `rustfmt`. Ensure `rustup`'s shim
     directory (`/opt/homebrew/opt/rustup/bin` or `$HOME/.cargo/bin`) precedes
     `/opt/homebrew/bin` on `PATH` so Homebrew `rustc` does not shadow the
     pinned toolchain (see [docs/development.md](docs/development.md#local-rust-edit-compile-debug-workflow)).
   - `cargo-nextest` (`cargo install cargo-nextest`; CI pins `0.9.151`).
   - Bun (`1.4.4`) if you edit `docs-site/`.
2. **Install multi-package dependencies.**
   ```sh
   npm run setup
   # Opt-in fast git worktree bootstrap (links matching node_modules + copies fresh libeasyhub_main_native):
   node scripts/worktree-setup.mjs --link
   # Optional: documentation site dependencies
   cd docs-site && bun install --frozen-lockfile
   ```
   `npm run setup` runs `scripts/worktree-setup.mjs`, which invokes
   `npm ci --prefer-offline --no-audit --no-fund` in parallel with
   `ONNXRUNTIME_NODE_INSTALL=skip` across the root package, `apps/desktop`,
   `packages/protocol-client`, `apps/mobile`, and `apps/relay`.
3. **Run TypeScript, generated-code, lint, and formatting checks.**
   ```sh
   npm run typecheck:packages     # protocol-client, protocol, workflows
   npm run typecheck              # packages + apps/desktop + apps/mobile
   npm run check:generated        # generated-code and drift checks (method args, brand assets, i18n, client inputs, core-src)
   npm run lint:changed           # Biome lint + format on changed files (matches CI)
   npm run lint                   # Biome lint (full repo)
   npm run format:check           # Biome format verification (full repo)
   ```
   Root `dprint.json` (Markdown) and `.taplo.toml` (TOML) are owned by
   EasyHub's built-in `tidy` tool (see [docs/code-tidy.md](docs/code-tidy.md))
   and are not wired into npm scripts or CI.
4. **Run Rust checks and nextest profiles (when touching `native/`).**
   ```sh
   npm run check:rustfmt          # cargo fmt --all -- --check across all 8 native/*/Cargo.lock workspaces + scripts/rust-core/tree-helper
   npm run lint:rust              # CI-parity core-lint (scripts/ci/clippy-dispatch.rs + scripts/ci/clippy-graph.mjs)
   cargo nextest run --profile agent --manifest-path native/core/Cargo.toml
   ```
   `npm run check:rustfmt` covers `--all`, the 7 standalone `native/easyhub-*`
   crates, and `scripts/rust-core/tree-helper` (matching `release-gate.yml`).
   `npm run lint:rust` mirrors CI's `core-lint` pass (`clippy-driver` on
   `easyhub-app-server-daemon` and its workspace dependency libraries/build
   scripts, plain `rustc` on the remaining targets; bare
   `cargo clippy --workspace --all-targets -- -D warnings` differs from CI).
   Nextest profiles in `native/core/.config/nextest.toml`:
   - `agent`: fast local workspace suite (skips heavy migration crash matrices).
   - `default`: all non-ignored workspace tests.
   - `ci`: CI's no-retry profile with slow/failure reporting.
   - `pg` and `services-pg`: `#[ignore]`d Postgres-backed suites (`--run-ignored only`, requires `EASYHUB_PG_RUNTIME`; see [docs/testing.md](docs/testing.md)).

   For faster local Rust rebuilds and backtrace line numbers, opt into
   `CARGO_PROFILE_DEV_INCREMENTAL=true` and
   `CARGO_PROFILE_DEV_DEBUG=line-tables-only` (documented in
   [docs/development.md](docs/development.md#local-rust-edit-compile-debug-workflow)).

## Repository architecture map

### JavaScript and TypeScript packages

| Path                        | Role                                                                       |
| --------------------------- | -------------------------------------------------------------------------- |
| `.` (`src/`, `bin/`, `scripts/`) | Published CLI launchers, built-in skills/workflows, Node test/CI scripts |
| `packages/protocol`         | Generated protocol v2 wire types and method table (`@easyhub/protocol`)    |
| `packages/protocol-client`  | Typed RPC client, reconnect ladder, feed store, session state fold         |
| `packages/workflows`        | Durable workflow state machine IR, parser, cycle validator, evaluator      |
| `apps/desktop`              | Electron desktop host (main process, preload bridge, React/Monaco UI)      |
| `apps/mobile`               | Capacitor iOS/Android shell around the remote web client                   |
| `apps/relay`                | Outbound WebSocket pairing relay and hosted web app                        |
| `apps/easyhubd-npm`         | Platform-specific npm wrapper package for `easyhubd`                       |
| `docs-site`                 | Astro Starlight documentation site (managed with Bun)                      |

### Rust workspace and standalone crates

- **Core workspace (`native/core/Cargo.toml`):** houses the shared Rust runtime
  and binaries (`easyhubd`, `easyhub`, `easyhub-askpass`, `easyhub-relay`),
  organized by layer:
  - *Protocol and daemon:* `easyhub-app-protocol`, `easyhub-app-server`,
    `easyhub-app-server-daemon`, `easyhub-app-server-client`,
    `easyhub-app-server-transport`, `easyhub-cli`, `easyhub-entry`.
  - *Agent core and tooling:* `easyhub-core*`, `easyhub-agent`, `easyhub-ai`,
    `easyhub-tools`, `easyhub-mcp`, `easyhub-acp`, `easyhub-codemode`,
    `easyhub-services`, `easyhub-scm`, `easyhub-exthost*`.
  - *Runtime and storage:* `easyhub-rt`, `easyhub-fsio` (centralized async I/O
    layer enforced via clippy), `easyhub-statefile`, `easyhub-store`,
    `easyhub-secrets`, `easyhub-sandboxing`, `easyhub-migrate`.
  - *Browser and remote:* `easyhub-browser-engine`, `easyhub-browser-policy`,
    `easyhub-browser-rules`, `easyhub-remote`, `easyhub-relay`, `easyhub-ssh`.
  - *Documents, rendering, and TUI:* `easyhub-office*`, `easyhub-ooxml*`,
    `easyhub-pdf*`, `easyhub-xlsx-formula`, `easyhub-raster`,
    `easyhub-imaging`, `easyhub-fonts`, `easyhub-tui*`, `easyhub-term*`.
- **Standalone crates under `native/`:** `easyhub-computer` (OS automation
  helper), `easyhub-graph` (tree-sitter + ast-grep code index),
  `easyhub-main-native` (desktop native addon), `easyhub-patch` (V4A patch
  engine), `easyhub-secure-desktop` (Windows secure desktop helper),
  `easyhub-spawn` (PTY/process manager), and `easyhub-window` (window capture).

## Before you open a pull request

While you work, `npm test -- --changed` (and
`npm test --prefix apps/desktop -- --changed`) runs only the tests your edits
reach. Before opening a pull request, run the full local gate and any
sub-package or Rust suites covering your changes:

```sh
npm run typecheck
npm run gate:local
# Sub-packages outside gate:local (run when relevant):
npm run test:relay
npm run test:mobile
npm run docs:check
```

`npm run gate:local` mirrors the `release-gate.yml` Node and desktop legs
(changelog locale check, root fast/slow, desktop fast/slow, desktop build,
`typecheck:packages`, and unreviewed-skip parity via `scripts/ci/check-skips.mjs`
on Linux/macOS). For visible changes, attach before/after screenshots or
a short recording.

## Security

Do not report vulnerabilities in public issues. Follow the
[security policy](SECURITY.md).
