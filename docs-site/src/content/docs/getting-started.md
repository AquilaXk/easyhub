---
title: Getting started
description: Download EasyHub, sign in, and run your first session.
---

## Download

Get the desktop app from the [releases page](https://github.com/AquilaXk/easyhub/releases). Build names follow this pattern:

| Platform                | File                                   |
| ----------------------- | -------------------------------------- |
| Windows (x64)           | `easyhub-desktop-win-x64.exe`          |
| macOS (Apple Silicon)   | `easyhub-desktop-mac-arm64.dmg`        |
| macOS (Intel)           | `easyhub-desktop-mac-x64.dmg`          |
| Linux (x64, AppImage)   | `easyhub-desktop-linux-x86_64.AppImage` |
| Linux (x64, .deb)       | `easyhub-desktop-linux-amd64.deb`      |
| Linux (ARM64, AppImage) | `easyhub-desktop-linux-arm64.AppImage` |
| Linux (ARM64, .deb)     | `easyhub-desktop-linux-arm64.deb`      |

Check the release assets for the builds that are actually published.

## Quick start

1. Install and open the app.
2. Sign in with a ChatGPT, Claude, Grok, or Muse Code account, or paste an API key.
3. Open a project folder and start a session. A five-step tutorial walks you through the rest.

If SmartScreen appears on Windows, choose **More info**, then **Run anyway**.

## Supported providers

- Anthropic API keys and Claude account OAuth
- OpenAI API keys and ChatGPT/Codex account OAuth
- Google via `agy acp` (account bridge) and Gemini API keys
- xAI API keys and Grok account OAuth
- Muse Code (Meta) account OAuth
- OpenRouter, DeepSeek, and OpenCode Go
- Built-in Local Provider: download and run models in the app (Windows x64 with an NVIDIA GPU)

Cursor and MiMo OAuth are off by default under **Settings, Developer**. Using them through OAuth risks account restrictions.

## Headless `easyhubd exec`

`easyhubd exec` runs one non-interactive, single-model session without personal memory, prior sessions, skills, MCP servers, or plugins:

```bash
easyhubd exec --provider openai-oauth --model gpt-5.6-sol --effort xhigh "fix the failing test"
```

Web search is off by default (`--web-search` enables it). This does not block shell networking, so headless exec is not an offline sandbox. Run `easyhubd exec --help` for the full reference.

## Next steps

- [User Guide: Installation & Setup](/user-guide/installation-and-setup/) ([한국어 사용자 가이드](/ko/user-guide/installation-and-setup/))
- [Models, Providers & Google `agy acp`](/user-guide/models-and-providers/)
- [Conversations, Checkpoints, Fork & Goals](/user-guide/conversations-and-goals/)
- [Context efficiency](/guides/context-efficiency/)
- [Git and GitHub](/guides/git-github-integration/)
- [Language servers](/guides/language-servers/)
- [Development, configuration, and testing](/reference/development/)

Found a bug or missing a feature? [Open an issue](https://github.com/AquilaXk/easyhub/issues) or email [support@aquilaxk.site](mailto:support@aquilaxk.site). EasyHub is licensed under Apache-2.0.
