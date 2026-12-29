---
title: Installation & Setup
description: Install EasyHub 0.2.0 on Windows, macOS, or Linux, run the easyhub CLI, and manage isolated workspace profiles.
sidebar:
  order: 1
---

EasyHub (v0.2.0, identifiable by the ribbon **EH** mark) ships as a native desktop application and a command-line runtime for Windows, macOS, and Linux. Every surface runs locally on your machine and connects only to the model providers, MCP servers, and self-hosted relays you configure.

## Desktop installation

Download the installer for your platform from the [GitHub Releases](https://github.com/AquilaXk/easyhub/releases) page:

| Platform | Package | Notes |
| --- | --- | --- |
| Windows (x64) | `easyhub-desktop-win-x64.exe` | If SmartScreen prompts, choose **More info → Run anyway**. |
| macOS (Apple Silicon) | `easyhub-desktop-mac-arm64.dmg` | Drag **EasyHub.app** into `/Applications`. |
| macOS (Intel) | `easyhub-desktop-mac-x64.dmg` | Drag **EasyHub.app** into `/Applications`. |
| Linux (x64) | `easyhub-desktop-linux-x86_64.AppImage` or `.deb` | Mark the AppImage executable (`chmod +x`) or install with `apt`. |
| Linux (ARM64) | `easyhub-desktop-linux-arm64.AppImage` or `.deb` | Native ARM64 desktop build. |

On first launch, EasyHub guides you through:

1. Selecting your display language and theme.
2. Connecting at least one model provider or signing in via `agy acp` / OAuth / API key.
3. Opening a project directory or Git repository to start your first session.

## The `easyhub` CLI

EasyHub provides the `easyhub` command-line interface alongside the desktop app. Install it globally with npm (Node 22.19+ or Node 24+ required) or run it directly from a source checkout:

```bash
npm install -g easyhub
easyhub --version
easyhub --help
```

### Interactive & headless execution

- **Launch or inspect runtime state**: run `easyhub` to start an interactive CLI session or inspect active daemons and configuration.
- **Single-model headless runs (`easyhubd exec`)**: execute a one-shot, non-interactive prompt without personal memory, prior sessions, skills, or MCP servers:

```bash
easyhubd exec --provider openai-oauth --model gpt-5.6-sol --effort high "fix the failing unit test"
```

Web search stays off by default in headless mode; pass `--web-search` to enable it for a single invocation. Run `easyhubd exec --help` for the complete flag reference.

## Isolated profiles

By default, EasyHub stores configuration, provider credentials, session transcripts, and caches in a single user data directory (`~/.easyhub` on macOS/Linux, `%USERPROFILE%\.easyhub` on Windows). When you want separate accounts, experimental MCP setups, or clean testing environments without touching your main workspace, use an isolated profile.

### Using `EASYHUB_DATA_DIR`

Point `EASYHUB_DATA_DIR` to any dedicated directory before launching the CLI or desktop binary:

```bash
EASYHUB_DATA_DIR="$HOME/.easyhub-work" easyhub
```

Each data directory keeps its own:

- Provider accounts, API keys, and fallback routing preferences
- Session history, checkpoints, and memory index
- Installed skills, workflows, and MCP server registry
- Built-in browser partition and local preview state

### Developer isolated desktop instances

When developing or testing EasyHub from source, use the isolated profile runner in `apps/desktop` so your active desktop profile is never modified:

```bash
npm run dev:isolated --prefix apps/desktop
```

See [Development, configuration, and testing](/reference/development/) for build prerequisites and environment flags.

## Next steps

- Configure accounts and fallback chains in [Models, Providers & Google `agy acp`](/user-guide/models-and-providers/).
- Learn how to steer sessions in [Conversations, Checkpoints, Fork & Goals](/user-guide/conversations-and-goals/).
- Switch to the Korean guide: [설치 및 초기 설정 (한국어)](/ko/user-guide/installation-and-setup/).
