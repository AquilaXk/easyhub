# TODO

- Publish the first EasyHub release (`npm run release:patch`, QA approval): installed npm packages fetch runtime assets from AquilaXk/easyhub releases and 404 until then.
- Run an EasyHub relay and set the default relay host and the mobile `EASYHUB_MOBILE_RELAY_ORIGIN`; remote pairing needs a user-configured relay until then.
- Get a code-signing certificate and restore the Windows signing step in `desktop-package.yml` with a new publisher pin.
- Re-record `remote-protocol-chat-{live,refusals}.core` fixtures on Windows (they still carry the old daemon's `binarySha256`).
- Rebuild `native/easyhub-browser-import/dist/easyhub-browser-import.exe` on Windows (`build.ps1`); the binary still has an old temp-file prefix.
- Install Rust 1.99.1 locally (rustup) so clippy `-D warnings` matches CI; 1.98 flags untouched files.
- `profile-import-native` test expects `/authenticate/i`; Node 24 says "bad decrypt". Widen the match or pin Node.
- Replace `docs/assets/desktop.png` with a fresh EasyHub screenshot (unreferenced, still shows the old UI).
- Confirm on Windows that boot cleanup of the retired `antigravity-oauth` files skips junctions.
