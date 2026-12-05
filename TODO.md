# TODO

- Finish the first release v0.1.0: `runtime-v0.1.0`, `graph-v0.1.0` and `voice-runtime-v0.1.0` are public and the app release is a hidden draft. Re-run Deploy (`native=auto`, `mobile=skip`) once the last run's failures are fixed; until then installed npm packages and the Release Gate's runtime downloads 404.
- Add the Apple (`MAC_CERTIFICATE_*`, `APPLE_API_*`, `IOS_DIST_*`) and Firebase secrets, then ship the mobile apps with Deploy `mobile=auto`; the first release skips mobile and packages macOS unsigned.
- Add `NPM_TOKEN` to publish the npm package.
- Add the EasyHub Google OAuth client secrets so builds embed a Google sign-in client.
- Run an EasyHub relay and set the default relay host and the mobile `EASYHUB_MOBILE_RELAY_ORIGIN`; remote pairing needs a user-configured relay until then.
- Get a code-signing certificate and restore the Windows signing step in `desktop-package.yml` with a new publisher pin.
- Re-record `remote-protocol-chat-{live,refusals}.core` fixtures on Windows (they still carry the old daemon's `binarySha256`).
- Install Rust 1.99.1 and cargo-nextest locally (rustup) so clippy `-D warnings` and `nextest --profile agent` match CI; Homebrew 1.98 flags untouched files.
- Fix the tests that fail only on this Mac and pass in CI: ko dates and plural categories (ICU data), the `leaseIsStale` PID check, `npm-launcher` copying Homebrew's node (`libnode.dylib`), and five desktop slow tests (`electron-fuses`, `remote-trimmed-bundle`, `branch-chip-dialog`, `composer-focus`, `session-switch-panes-memory`).
- Move `scripts/ci/release-gate-wiring.test.mjs` (13-16s) to the slow lane.
- Give the darwin-x64 desktop lanes a new runner before GitHub retires `macos-15-intel`.
- Drop the leftover self-hosted Mac cleanup steps in `desktop-package.yml` and update the `core-select.mjs` runner comment.
- Replace `docs/assets/desktop.png` with a fresh EasyHub screenshot (unreferenced, still shows the old UI).
- Confirm on Windows that boot cleanup of the retired `antigravity-oauth` files skips junctions.
- Offer to save a password when the user signs in on a site in the built-in browser; today only chat-typed and manually added logins reach the vault.
- Try the guided password import on Windows and macOS with a real Chrome export (DPAPI, Keychain prompt, Downloads watcher); only fakes cover it so far.
- Cache the verified ancestor directory in the fs path guard (`symlink_target_refusal`) so a large glob stats each parent once, not once per entry; Windows pays about 8 `lstat` calls per walked file today.
- If `connector_accounts_suite::the_connector_instructions_list_its_accounts_before_the_servers_own` times out again on macOS, read its new panic message; a group stuck in Starting needs a startup bound on the connector group's `initialize()` wait.
