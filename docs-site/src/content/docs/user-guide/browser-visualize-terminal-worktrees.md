---
title: Browser, Visualize, Terminal & Worktrees
description: Use the built-in browser with Apache-2.0 Chrome CSV/v10 password import, render interactive visuals, run integrated terminals, and isolate parallel Git worktrees.
sidebar:
  order: 5
---

EasyHub pairs the coding agent with four integrated workspace surfaces so you can inspect apps, review rich artifacts, run shell commands, and isolate parallel Git branches without switching windows.

## Built-in Browser

The **Browser** pane embeds a real Chromium session inside EasyHub for testing local dev servers, authenticating with web portals, and inspecting live DOM state.

### In-app sign-in & session persistence

- Sign in directly inside the built-in browser pane using standard web login flows (including OAuth popups and MFA prompts).
- Session cookies and storage stay isolated inside EasyHub's dedicated browser profile partition and persist across restarts.
- When an agent automates browser steps, EasyHub pauses cleanly if you take over manually (`USER_INTERACTED`) and resumes only when you confirm.

### Password import (Apache-2.0 Chrome CSV & v10 only)

To help you sign in quickly inside the built-in browser, EasyHub provides a clean-room, Apache-2.0 licensed password importer supporting **two methods only**:

1. **Chrome CSV import**: Export passwords from Chrome as a CSV file (`chrome://password-manager/settings` → Export passwords), import them into EasyHub's encrypted local store, and delete the temporary CSV file afterward.
2. **Legacy Chrome v10 local database import**: Read standard Chrome `v10` encrypted login entries where permitted by the OS keychain.

> **Important scope boundaries**: EasyHub intentionally does **not** bundle any GPL third-party password sidecars, does **not** bypass Chrome `v20` App-Bound Encryption, and does **not** import browser cookies from external browsers. Use in-app sign-in for active web sessions.

## Visualize pane

The **Visualize** pane renders rich outputs beside your conversation:

- **Local HTML previews**: Live-rendered single-file or local web previews with bounded resource loading. See [Local HTML previews](/guides/local-page-previews/).
- **Charts & diagrams**: Interactive ECharts visualizations, Mermaid flowcharts/sequence diagrams, and KaTeX math.
- **Document previews**: Inspect PDFs, Markdown documents, spreadsheets, presentations, and Office files directly in the workspace. Password-protected HWP files fail closed with an `HWP_ENCRYPTED` notice so you know to unlock or export them first.

## Integrated Terminal

Open the **Terminal** dock to run interactive shells alongside the agent:

- Run multiple named tabs per project with full PTY support (`xterm`).
- Monitor background processes started by the agent (dev servers, test watchers, build loops) from the Activity Island and stop or inspect them with one click.
- Terminal sessions respect your project directory and active worktree path automatically.

## Git Worktrees & Source Control

When working on multiple tasks at once, use **Git Worktrees** so each session edits its own checkout on its own branch without clobbering uncommitted files:

- Create or switch worktrees from the workspace header or Source Control dock.
- EasyHub tracks workspace activity in the shared Git directory so branch switches, merges, and worktree cleanups never interrupt an active prompt or background command.
- Source Control commits require a manual summary (with optional description), display localized relative and exact commit timestamps in the History tab, and block protected force-pushes (`FORBIDDEN_FORCE_PUSH`).

See [Git & GitHub](/guides/git-github-integration/) for repository locks, PR reviews, and Actions workflows.

## Related guides

- [Local HTML previews](/guides/local-page-previews/)
- [Git & GitHub](/guides/git-github-integration/)
- Korean version: [내장 브라우저, 시각화, 터미널 및 워크트리 (한국어)](/ko/user-guide/browser-visualize-terminal-worktrees/)
