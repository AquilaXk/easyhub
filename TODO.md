# TODO

- Publish the first EasyHub release (`npm run release:patch`, QA approval); it no longer needs `NPM_TOKEN` or the relay secrets: installed npm packages fetch runtime assets from AquilaXk/easyhub releases and 404 until then.
- Add `NPM_TOKEN` to publish the npm package.
- Decide how releases get the Google OAuth client: `release.yml` and `easyhubd-build.yml` still require `EASYHUB_GOOGLE_OAUTH_CLIENT_ID`/`_SECRET`, and `easyhub-mcp` (`build.rs`, `connectors.rs`) embeds and reads them for the Google connectors.
- Run an EasyHub relay and set the default relay host and the mobile `EASYHUB_MOBILE_RELAY_ORIGIN`; remote pairing needs a user-configured relay until then.
- Get a code-signing certificate and restore the Windows signing step in `desktop-package.yml` with a new publisher pin.
- Re-record `remote-protocol-chat-{live,refusals}.core` fixtures on Windows (they still carry the old daemon's `binarySha256`).
- Install Rust 1.99.1 locally (rustup) so clippy `-D warnings` matches CI; 1.98 flags untouched files.
- Replace `docs/assets/desktop.png` with a fresh EasyHub screenshot (unreferenced, still shows the old UI).
- Confirm on Windows that boot cleanup of the retired `antigravity-oauth` files skips junctions.
- Offer to save a password when the user signs in on a site in the built-in browser; today only chat-typed and manually added logins reach the vault.
- Try the guided password import on Windows and macOS with a real Chrome export (DPAPI, Keychain prompt, Downloads watcher); only fakes cover it so far.
