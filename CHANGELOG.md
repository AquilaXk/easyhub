# Changelog

Notable changes, newest first. The Deploy pipeline refuses to release while
the Unreleased section is empty, and stamps it with the released version.

## Unreleased

### Added

- Custom image providers now support image generation and editing, with public plain-HTTP endpoints blocked by default.
- Added sandboxed JavaScript tool orchestration (`codemode`) to run multi-step tool calls inside an isolated worker.
- Added in-view transcript search (`Ctrl+F`) in the terminal UI, along with Unicode diagram rendering, inline terminal images, clickable hyperlinks, and terminal session resume.
- Added scoped session pause and resume checkpoints, opt-in summaries when rewinding abandoned branches, and opt-in progress nudges during long silent runs.
- Added an unsigned macOS floating notification panel with an audio chime, plus arm64 updater support with SHA-512 verification.
- Updated EasyHub branding across the desktop app, web pages, and icons to the new ribbon EH logo.

### Improved

- Next-message suggestions now cancel as soon as you start typing, enforce timeouts, and run at lower effort.
- Expanded turn snapshots to cover plain directories and conflict-aware restore, and kept terminal output available after background processes exit.
- Improved prompt caching during tool and approval pauses, keyword search for deferred tools, and automatic resumption of interrupted MCP streams.
- Sped up session history loading, rewind, purge, room saves, usage summaries, workspace file sorting, remote video encoding, and image and PDF rendering.

### Fixed

- Improved detection of stalled responses, silent or zero-output stops, context-limit overflows, and nested gateway errors across providers.
- Fixed browser profile import with Downloads folder monitoring, surfaced effort judge model installation failures in status and logs, and displayed webhook naming rules inline.
- Fixed background side-question effort limits and cancellation races, along with terminal input handling for delayed responses.
- Restored Windows installer signing and fixed Git worktree status checks on non-English locales.

### Security

- Extended project trust checks to prompt hooks and project instruction files before running or loading them.
- Hardened MCP OAuth connections with issuer verification, and tightened sandbox isolation, SSH client defaults, and background terminal session authentication.

## v0.1.0 - 2026-12-04

- Chrome passwords import in one guided flow: EasyHub reads what it can directly (Windows, macOS), then opens Chrome's export page, finds the exported CSV in Downloads, imports it and deletes it. Firefox, Bitwarden, 1Password and LastPass exports work too. Passwords that differ from saved ones wait for your choice, and the import can be undone. Cookie import is removed.

First EasyHub release. See `NOTICE.md` for origin and license attribution.
