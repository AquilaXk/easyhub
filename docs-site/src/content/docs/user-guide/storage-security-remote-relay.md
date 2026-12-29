---
title: Storage, Security Guards, Remote & Relay
description: Manage local disk usage, understand fail-closed security guards, connect from mobile or remote clients, and configure a self-hosted relay.
sidebar:
  order: 6
---

EasyHub is designed to keep your code, credentials, and execution state under local control while offering optional remote access when you need to monitor or approve work away from your desk.

## Storage management

All persistent state lives under your EasyHub data directory (`~/.easyhub` by default, or `EASYHUB_DATA_DIR` when isolated):

- **Sessions & checkpoints**: Transcripts, turn checkpoints, and attachment caches.
- **Memory store**: Optional local memory index and database runtime.
- **Backups & logs**: Rotating configuration backups and diagnostic logs.

### Keeping disk usage healthy

- Open **Settings → Storage** to inspect disk usage by category (sessions, checkpoints, browser cache, local models, logs) and prune old caches safely.
- Archive or delete completed sessions when you no longer need their checkpoint snapshots.
- If the drive runs out of space or hits a user quota, EasyHub reports `ENOSPC` / `EDQUOT` immediately and halts writes rather than silently truncating session files.

## Security guards

EasyHub enforces defense-in-depth, fail-closed guards around agent actions:

- **Approval gates**: Shell commands, file writes outside the active workspace, GitHub mutations, and computer-use actions require explicit user approval according to your active permission mode.
- **Host-only escalation (`REMOTE_DESKTOP_ONLY`)**: Elevating a session to *"Allow all actions"* can only be confirmed directly on the host desktop—never remotely from a phone or paired client.
- **Protected Git guards**: Destructive Git actions such as force-pushing protected branches are refused (`FORBIDDEN_FORCE_PUSH`).
- **Bounded untrusted parsing**: Archive extraction, document parsers, and web fetches enforce strict byte, entry-count, and nesting limits, failing closed when limits are exceeded (`ARCHIVE_LIMIT_EXCEEDED`).
- **Credential scrubbing**: Embedded URL credentials and secrets are masked before diagnostic text reaches UI details or logs.

For computer-use authorization and execution boundaries, read [Reliability & authorization](/computer-use/computer-use-reliability/) and [Execution boundaries](/computer-use/computer-use-execution-policy/).

## Remote & Mobile access

EasyHub supports connecting to your desktop host from another machine or a companion mobile client:

- **Direct transport & WebRTC live view**: Stream session updates, approve pending actions, and view the live workspace over peer-to-peer WebRTC when direct connectivity is available. See [Direct transport](/remote/remote-transport/) and [Live view over WebRTC](/remote/remote-webrtc/).
- **SSH remote workspaces**: Connect EasyHub directly to remote Linux/macOS development servers over SSH. See [SSH servers](/remote/ssh-remote/).

## Self-hosted Relay

When your desktop host and remote/mobile client sit behind NATs or firewalls that block direct peer-to-peer connections, you can route encrypted signaling and traffic through your **own self-hosted relay** (`apps/relay` in this repository).

> **Zero default cloud relay**: EasyHub does **not** connect to any default vendor-hosted relay server and does **not** ship third-party hosted mobile beta links. Remote relay signaling works only after you deploy and enter your own relay URL.

### Configuring your relay

1. Deploy `apps/relay` on a host you control behind HTTPS/WSS.
2. In EasyHub Desktop, open **Settings → Remote → Relay** and enter your self-hosted relay URL.
3. Generate a one-time pairing code on the desktop host and enter it on your remote or mobile client.
4. Revoke paired devices anytime from **Settings → Remote → Paired devices**.

## Related guides

- [Direct transport](/remote/remote-transport/)
- [Whole-PC screen source](/remote/remote-screen/)
- [SSH servers](/remote/ssh-remote/)
- Korean version: [저장소, 보안 가드, 원격 및 셀프호스트 릴레이 (한국어)](/ko/user-guide/storage-security-remote-relay/)
