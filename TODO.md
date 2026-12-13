# TODO

- Publish the `effort-judge-v7` release assets (`model.onnx`, `tokenizer.json`, `calibration.json` referenced by `src/runtime/effort-judge/model-manifest.json`) or gate/remove the check in `scripts/post-release-check.mjs` so `Deploy`'s `post-release-check` passes.
- Keep the push Release Gate on `main` green so a Deploy reuses its verdict (the gate proof) and runs only the release jobs instead of the whole 2-3 hour gate.
- Run a Deploy rehearsal (`rehearsal=true`) before each release that changes the release workflows or native assets; it publishes nothing.
- Resolve SonarCloud `new_coverage=0.0%` on the Quality Gate (upload coverage reports in `.github/workflows/sonarcloud.yml` or adjust the Quality Gate condition in SonarCloud), then enable `-Dsonar.qualitygate.wait=true` in `.github/workflows/sonarcloud.yml`.
- Compile-verify `EasyHubDownloadHandler` in `apps/mobile/ios/App/App/EasyHubNativeBridge.swift` in Xcode once Apple signing is set up.
- Cache Rust builds in CI (for example a separated cargo target cache or external sccache) for `core-build`, `core-tests`, and `easyhubd` legs; `release-gate.yml` skips saving cache when `inputs.gate == 'release'` and `easyhubd-build.yml` has no compiled `target` cache.
- Give the darwin-x64 lanes a new runner before GitHub retires `macos-15-intel` (`release.yml:781,796`, `build-runtime.yml:109`, and `smoke-runtime.yml:51`).
- Add the Apple (`MAC_CERTIFICATE_*`, `APPLE_API_*`, `IOS_DIST_*`) and Firebase secrets, then ship the mobile apps with Deploy `mobile=auto`; the first release skips mobile and packages macOS unsigned.
- Add `NPM_TOKEN` to publish the npm package.
- Add the EasyHub Google OAuth client secrets so builds embed a Google sign-in client.
- Run an EasyHub relay and set the default relay host and the mobile `EASYHUB_MOBILE_RELAY_ORIGIN`; remote pairing needs a user-configured relay until then.
- Get a code-signing certificate and restore the Windows signing step in `desktop-package.yml` with a new publisher pin.
- Re-record `remote-protocol-chat-{live,refusals}.core` fixtures on Windows (they still carry the old daemon's `binarySha256`), then point `apps/desktop/src/shared/core-lanes/service-route.ts` to `../desktop-runtime/` and delete the temporary `apps/desktop/src/shared/core-src/runtime/agent/orchestrator/session/agent-room.{mjs,d.mts}` shim.
- Confirm on Windows that boot cleanup of the retired `antigravity-oauth` files skips junctions (add a Windows junction test in `native/core/crates/easyhub-core-config/src/config/retired_files.rs` and verify reparse point handling in `native/core/crates/easyhub-statefile/src/publish.rs:331-343`).
- Try the guided password import on Windows and macOS with a real Chrome export (DPAPI, Keychain prompt, Downloads watcher); only fakes cover it so far.
- If `connector_accounts_suite::the_connector_instructions_list_its_accounts_before_the_servers_own` times out again on macOS, read its new panic message and bound the connector group `initialize()` wait (`server.rs:981` `startup_timeout = None`, `connector_transport.rs:345-350`).
- Migrate remaining `#[allow(clippy::disallowed_*)]` attributes in `native/core/crates` (100 production attributes across 75 files — mostly non-fsio allowances like `tokio::sync` locks, `rusqlite`, `std::process::Command`, `tokio::time`, `procfs`, `block_in_place`, plus pre-runtime/one-shot/dedicated-thread fs sites — plus 24 in `build.rs` and 562 in tests/harnesses) to `easyhub-fsio` lane proof tokens where a lane applies.
