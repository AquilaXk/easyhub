---
title: Models, Providers & Google agy acp
description: Configure model providers, sign in to Google through agy acp, manage multiple accounts, and set up automatic quota fallback.
sidebar:
  order: 2
---

EasyHub lets you mix models across providers inside a single workspace, assign dedicated models to specific roles, and automatically fail over when one account hits a rate limit or usage quota.

## Supported providers

Configure providers in **Settings → Providers** (or via CLI configuration):

| Provider | Sign-in / Authentication | Notes |
| --- | --- | --- |
| **Anthropic (Claude)** | Claude account OAuth or Anthropic API key | Supports adaptive and explicit reasoning effort. |
| **OpenAI (ChatGPT / Codex)** | ChatGPT/Codex OAuth or OpenAI API key | Supports fast, standard, and high-effort tiers. |
| **Google** | **`agy acp`** (CLI agent bridge) or Gemini API key | Account sign-in for Google runs **only** through `agy acp`; legacy standalone OAuth bridges are not supported. |
| **xAI (Grok)** | Grok account OAuth or xAI API key | Available for coding and general reasoning sessions. |
| **Muse Code** | Muse Code account OAuth | First-class OAuth flow in Settings. |
| **OpenRouter / DeepSeek / OpenCode Go** | Provider API key | Bring custom or open-weight endpoints. |
| **Built-in Local Provider** | Local model weights | Download and run local models directly on Windows x64 with an NVIDIA GPU. |

Optional experimental OAuth connectors remain disabled by default under **Settings → Developer**.

## Google via `agy acp`

EasyHub integrates Google accounts exclusively through the `agy acp` command-line protocol bridge:

1. Ensure the `agy` CLI is installed and available on your `PATH`.
2. Sign in to one or more Google accounts in `agy` using its standard account manager.
3. In EasyHub, open **Settings → Providers → Google (`agy acp`)** and enable the `agy acp` provider.
4. Select your preferred Google model in the composer model picker or route rules.

Why `agy acp` only? EasyHub delegates Google authentication, token refresh, and account isolation strictly to the supported `agy` runtime rather than embedding undocumented OAuth flows.

## Multi-account management

You can attach multiple accounts to the same provider—for example, a personal subscription and a team API key, or multiple `agy acp` Google accounts:

- Give each account a clear label (such as `personal`, `work`, or `backup-key`) so notices and usage meters identify which credential handled a turn.
- Keep separate rate-limit and spend counters per account.
- Pin a specific account to a project or session when billing or data-residency boundaries apply.

## Quota monitoring & automatic fallback

When an active account or model encounters a temporary limit (`QUOTA_EXHAUSTED`, `RATE_LIMITED`, out-of-credits, or service overload):

1. EasyHub classifies the error code and records the reset window when the provider reports one.
2. If you configured a **fallback chain**, EasyHub switches automatically to the next eligible account or model and posts an inline notice in the transcript (`<from> <reason> — switched to <to>.`).
3. Once the cooldown expires, subsequent turns return to your primary model automatically.

### Setting up a fallback chain

1. Open **Settings → Models & Routing**.
2. Choose your **Primary** model and account.
3. Add one or more **Fallback** entries in priority order (for instance: primary subscription → secondary account → API key or alternate provider).
4. Test the route with a quick prompt and verify the active model badge in the composer footer.

## Reasoning effort

EasyHub adjusts thinking budget per turn or follows an explicit setting (`None`, `Minimal`, `Low`, `Medium`, `High`, `XHigh`, `Max`). Use **Auto** reasoning effort to save tokens on routine edits while reserving deep reasoning for multi-file debugging and architecture work. See [Auto reasoning effort](/guides/auto-reasoning-effort/) for the full classifier rules.

## Related guides

- [Context efficiency](/guides/context-efficiency/)
- [Conversations, Checkpoints, Fork & Goals](/user-guide/conversations-and-goals/)
- Korean version: [모델, 공급자 및 Google `agy acp` (한국어)](/ko/user-guide/models-and-providers/)
