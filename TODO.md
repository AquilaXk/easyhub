# TODO

- Publish the `effort-judge-v7` model release assets (`model.onnx`, `tokenizer.json`, `calibration.json` referenced by `src/runtime/effort-judge/model-manifest.json`) and set repository variable `CHECK_EFFORT_JUDGE=true` when shipping the effort-judge model.
- Keep the push Release Gate on `main` green so a Deploy reuses its verdict (the gate proof) and runs only the release jobs instead of the whole 2-3 hour gate.
- Run a Deploy rehearsal (`rehearsal=true`) before each release that changes the release workflows or native assets; it publishes nothing.
- Compile-verify `EasyHubDownloadHandler` in `apps/mobile/ios/App/App/EasyHubDownloadHandler.swift` in Xcode once Apple signing is set up.
- Give the darwin-x64 lanes a new runner before GitHub retires `macos-15-intel` (`release.yml:781,796`, `build-runtime.yml:109`, and `smoke-runtime.yml:51`).
- Add the Apple (`MAC_CERTIFICATE_*`, `APPLE_API_*`, `IOS_DIST_*`) and Firebase secrets, then ship the mobile apps with Deploy `mobile=auto`; the first release skips mobile and packages macOS unsigned.
- Add `NPM_TOKEN` to publish the npm package.
- Add the EasyHub Google OAuth client secrets so builds embed a Google sign-in client.
- Run an EasyHub relay and set the default relay host and the mobile `EASYHUB_MOBILE_RELAY_ORIGIN`; remote pairing needs a user-configured relay until then.
- Get a code-signing certificate and restore the Windows signing step in `desktop-package.yml` with a new publisher pin.
- Re-record `remote-protocol-chat-{live,refusals}.core` fixtures on Windows (they still carry the old daemon's `binarySha256`), then point `apps/desktop/src/shared/core-lanes/service-route.ts` to `../desktop-runtime/` and delete the temporary `apps/desktop/src/shared/core-src/runtime/agent/orchestrator/session/agent-room.{mjs,d.mts}` shim.
- Confirm on Windows that boot cleanup of the retired legacy OAuth files skips junctions (add a Windows junction test in `native/core/crates/easyhub-core-config/src/config/retired_files.rs` and verify reparse point handling in `native/core/crates/easyhub-statefile/src/publish.rs:331-343`).
- Try the guided password import on Windows and macOS with a real Chrome export (DPAPI, Keychain prompt, Downloads watcher); only fakes cover it so far.
- If `connector_accounts_suite::the_connector_instructions_list_its_accounts_before_the_servers_own` times out again on macOS, read its new panic message and bound the connector group `initialize()` wait (`server.rs:981` `startup_timeout = None`, `connector_transport.rs:345-350`).
- Migrate remaining `#[allow(clippy::disallowed_*)]` attributes in `native/core/crates` (100 production attributes across 75 files — mostly non-fsio allowances like `tokio::sync` locks, `rusqlite`, `std::process::Command`, `tokio::time`, `procfs`, `block_in_place`, plus pre-runtime/one-shot/dedicated-thread fs sites — plus 24 in `build.rs` and 562 in tests/harnesses) to `easyhub-fsio` lane proof tokens where a lane applies.

## Code readability & maintainability

- Break up `packages/protocol-client/src/client.ts` (2,524 lines) by responsibility once `remote-protocol-chat-{live,refusals}.core` fixtures can be re-recorded on Windows (its exact SHA-256 is pinned in both fixture manifests alongside `service-route.ts`).

## Developer experience (DX)

- Clean up `biome.json`: remove the duplicate ignore entries on lines 37-42 (`!**/.tmp*`, `!**/.easyhub*`, `!**/.bench*`), include `bin/**`, `apps/easyhubd-npm/**`, and `docs-site/**` (JS/TS/CSS) in `files.includes`, and pay down avoidable `biome-ignore` suppressions (currently 709 across non-test JS/TS files, 735 total).
- Align standalone Rust crate manifests with `native/core` (`edition = "2024"`, removing stale `rust-version = "1.87"` in favor of the inherited repo-root `rust-toolchain.toml`, and adding `[lints.rust]`/`[lints.clippy]` deny rules `unsafe_op_in_unsafe_fn`, `unused_must_use`, `await_holding_lock`, `await_holding_refcell_ref`, `dbg_macro`): `native/easyhub-computer/Cargo.toml`, `native/easyhub-secure-desktop/Cargo.toml`, `native/easyhub-window/Cargo.toml`, `native/easyhub-main-native/Cargo.toml` (all `edition = "2021"`, `rust-version = "1.87"`, no `[lints]`), and `native/easyhub-graph/Cargo.toml` (`edition = "2021"`, no `[lints]`); also normalize CRLF line endings in `native/easyhub-spawn/Cargo.toml`.
- Tighten TypeScript diagnostics by eliminating the remaining 51 production explicit `any` annotations (led by `apps/desktop/src/main/browser/auto-sign-in.ts` with 8) and auditing the 54 non-test `@ts-expect-error` suppressions (56 total).
