# Changelog

Notable changes, newest first. The Deploy pipeline refuses to release while
the Unreleased section is empty, and stamps it with the released version.

## Unreleased

- Chrome passwords import in one guided flow: EasyHub reads what it can directly (Windows, macOS), then opens Chrome's export page, finds the exported CSV in Downloads, imports it and deletes it. Firefox, Bitwarden, 1Password and LastPass exports work too. Passwords that differ from saved ones wait for your choice, and the import can be undone. Cookie import is removed.

## v0.1.0 - 2026-12-04

First EasyHub release, derived from mixdog. See `NOTICE.md` for its origin and license attribution.
