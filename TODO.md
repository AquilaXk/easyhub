# TODO

- Finish the first release v0.1.0: `runtime-v0.1.0`, `graph-v0.1.0` and `voice-runtime-v0.1.0` are public and the app release is a hidden draft. The last Deploy (run 47527505788) failed on two things, being fixed on branch `fix/mac-x64-build-and-lease` (worktree `../easyhub-wt-mac-x64`, not pushed yet): the `easyhubd` x86_64-apple-darwin build passed the 90-minute job limit on `macos-15-intel` (move it to an arm64 `macos-15` cross build with Rosetta for the run steps, timeout 120), and the flaky macOS test `easyhub-workspace media_lease::tests::the_owners_timer_ends_an_untouched_lease_at_its_deadline_and_every_removal_ends_its_event` (media_lease.rs:804). Review that branch, push it, run `easyhubd-build.yml` alone to confirm the x64 leg, then Deploy (`native=auto`, `mobile=skip`). Until the app release is public, installed npm packages and the Release Gate's runtime downloads 404.
- Keep the push Release Gate on `main` green after the first release, so a Deploy reuses its verdict (the gate proof) and runs only the release jobs instead of the whole 2-3 hour gate.
- Run a Deploy rehearsal (`rehearsal=true`) before each release that changes the release workflows or native assets; it publishes nothing.
- Cache Rust builds in CI (for example sccache or a cargo target cache) for the core-build, core-tests and easyhubd legs; macOS `core-build` takes about 50 minutes and the darwin-x64 `easyhubd` build 57-70 minutes from cold.
- Decide on a self-hosted macOS runner (this Mac, workspace on the external SSD) for the release's macOS jobs; hosted macOS queued up to 104 minutes per Deploy.
- Add the Apple (`MAC_CERTIFICATE_*`, `APPLE_API_*`, `IOS_DIST_*`) and Firebase secrets, then ship the mobile apps with Deploy `mobile=auto`; the first release skips mobile and packages macOS unsigned.
- Add `NPM_TOKEN` to publish the npm package.
- Add the EasyHub Google OAuth client secrets so builds embed a Google sign-in client.
- Run an EasyHub relay and set the default relay host and the mobile `EASYHUB_MOBILE_RELAY_ORIGIN`; remote pairing needs a user-configured relay until then.
- Get a code-signing certificate and restore the Windows signing step in `desktop-package.yml` with a new publisher pin.
- Re-record `remote-protocol-chat-{live,refusals}.core` fixtures on Windows (they still carry the old daemon's `binarySha256`).
- Give the darwin-x64 desktop lanes a new runner before GitHub retires `macos-15-intel`.
- Replace `docs/assets/desktop.png` with a fresh EasyHub screenshot (unreferenced, still shows the old UI).
- Confirm on Windows that boot cleanup of the retired `antigravity-oauth` files skips junctions.
- Offer to save a password when the user signs in on a site in the built-in browser; today only chat-typed and manually added logins reach the vault.
- Try the guided password import on Windows and macOS with a real Chrome export (DPAPI, Keychain prompt, Downloads watcher); only fakes cover it so far.
- If `connector_accounts_suite::the_connector_instructions_list_its_accounts_before_the_servers_own` times out again on macOS, read its new panic message; a group stuck in Starting needs a startup bound on the connector group's `initialize()` wait.
