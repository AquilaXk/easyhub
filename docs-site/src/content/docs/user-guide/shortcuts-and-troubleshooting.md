---
title: Keyboard Shortcuts & Troubleshooting
description: Desktop keyboard shortcuts, /doctor diagnostics, common coded error fixes, and support channels for EasyHub.
sidebar:
  order: 7
---

Use keyboard shortcuts to navigate sessions and workspace docks quickly, and consult the error table below when EasyHub reports a structured error code.

## Keyboard shortcuts

On macOS, substitute `Cmd` (`⌘`) for `Ctrl` where indicated.

### Composer & conversations

| Action | macOS | Windows / Linux |
| --- | --- | --- |
| Send message | `Enter` | `Enter` |
| Insert newline in composer | `Shift + Enter` | `Shift + Enter` |
| New conversation | `Cmd + N` | `Ctrl + N` |
| Focus composer | `Cmd + L` | `Ctrl + L` |
| Stop active generation | `Esc` | `Esc` |
| Recall previous prompt | `Up` (at top of composer) | `Up` (at top of composer) |
| Open slash command palette | `/` | `/` |

### Navigation & workspace panes

| Action | macOS | Windows / Linux |
| --- | --- | --- |
| Command palette | `Cmd + K` | `Ctrl + K` |
| Toggle left sidebar | `Cmd + B` | `Ctrl + B` |
| Toggle bottom Terminal dock | ``Cmd + ` `` | ``Ctrl + ` `` |
| Switch to Source Control | `Cmd + Shift + G` | `Ctrl + Shift + G` |
| Commit staged/selected files | `Cmd + Enter` | `Ctrl + Enter` |
| Open Settings | `Cmd + ,` | `Ctrl + ,` |

### Approvals & quick choices

| Action | Shortcut |
| --- | --- |
| Select numbered approval option | `1` – `9` |
| Defer / dismiss prompt | `Esc` |

## Built-in diagnostics (`/doctor`)

Run `/doctor` in any conversation (or from the CLI) to inspect:

- Active Node/runtime version and native module health
- Provider authentication status (including `agy acp` reachability)
- Git, GitHub CLI (`gh`), and language server availability
- MCP server startup status and tool-surface token usage
- Local storage permissions and memory database state

## Common coded errors & recovery

EasyHub translates structured backend error codes into your active UI language while keeping the raw diagnostic message under **Show details**:

| Code | Meaning | Recommended action |
| --- | --- | --- |
| `ENOSPC` / `EDQUOT` | Disk full or user storage quota exceeded. | Free disk space or clear old caches in **Settings → Storage**, then retry. |
| `QUOTA_EXHAUSTED` | Provider account reached its usage limit. | Wait for reset, switch accounts, or enable a fallback chain in **Settings → Models & Routing**. |
| `AUTH_REQUIRED` | Provider sign-in expired or missing. | Re-authenticate in **Settings → Providers** (or sign in via `agy` for Google `agy acp`). |
| `FORBIDDEN_FORCE_PUSH` | Force-pushing to a protected branch was blocked. | Push normally or create a feature branch. |
| `STALE_REF` | Local Git ref or file state is out of date. | Fetch/refresh the repository and retry. |
| `APPROVAL_DENIED` | A gated action was rejected. | Review the command or file diff and approve if intended. |
| `USER_INTERACTED` | Browser/computer automation paused because you took control. | Click **Resume** when ready for the agent to continue. |
| `MCP_SPAWN_FAILED` | An MCP server command failed to start. | Verify command, args, and `PATH` in **Extensions → MCP Servers** and inspect **Show details**. |
| `HWP_ENCRYPTED` | Document is password-protected. | Unlock the HWP file or export an unencrypted copy before attaching it. |
| `REMOTE_DESKTOP_ONLY` | Action requires local host confirmation. | Confirm the setting directly on the desktop computer. |

## Getting help

- **Documentation**: [https://aquilaxk.github.io/easyhub/](https://aquilaxk.github.io/easyhub/)
- **Bug reports & feature requests**: [GitHub Issues](https://github.com/AquilaXk/easyhub/issues)
- **Support email**: [support@aquilaxk.site](mailto:support@aquilaxk.site)

When reporting a bug, include your EasyHub version (`0.2.0`), OS/architecture, `/doctor` output, and the redacted text from **Show details** (never include API keys or tokens).

## Related guides

- [Installation & Setup](/user-guide/installation-and-setup/)
- Korean version: [단축키 및 문제 해결 (한국어)](/ko/user-guide/shortcuts-and-troubleshooting/)
