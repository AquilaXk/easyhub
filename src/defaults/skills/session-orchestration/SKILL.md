---
name: session-orchestration
description: Coordinate EasyHub daemon sessions, handoffs, and scoped orchestration via CLI or MCP.
when_to_use: 'Handing off EasyHub sessions, checking status or logs, or driving the daemon via CLI or MCP.'
---

# Session orchestration and handoff

Use the EasyHub daemon CLI or inbound orchestration MCP server to inspect, start, coordinate, and stop sessions across workspaces without guessing identifiers or bypassing permission scopes.

## Resource-oriented CLI workflow

Control a running daemon through `easyhub thread` (alias `easyhub agent`) and `easyhub usage`:

- List active sessions before selecting a target: `easyhub thread ls [--cwd <path>] [--limit <n>] [--json]`
- Start a new session in a project directory: `easyhub thread start --project <path> [--provider <name>] [--model <name>] [prompt...]`
- Send a follow-up turn to an existing thread ID: `easyhub thread send <thread-id> <message...>`
- Wait for an active turn to settle with an explicit timeout: `easyhub thread wait <thread-id> --timeout-secs <n>`
- Read recent transcript items: `easyhub thread logs <thread-id> [--limit <n>] [--json]`
- Interrupt an active turn cleanly: `easyhub thread stop <thread-id>`
- Inspect daemon usage metrics: `easyhub usage [--dashboard] [--thread <thread-id>] [--json]`

## Inbound MCP orchestration

When driving EasyHub from an external MCP client over loopback HTTP+Bearer or stdio:

- Authenticate with a revocable service token from `AccessPolicyStore` or a scoped session token.
- Request only the minimum semantic permission set needed (`daemon.read`, `workspace.read`, `workspace.write`). Permissions are attenuation-only and cannot be escalated within a session.
- Prefer read-only tools first (`easyhub_daemon_status`, `easyhub_thread_list`, `easyhub_thread_status`, `easyhub_usage_summary`) before invoking mutating tools (`easyhub_thread_start`, `easyhub_thread_send`, `easyhub_thread_stop`).

## Handoff discipline

1. Never invent thread IDs; always read them from `thread ls`, `thread start`, or the prior handoff note.
2. Include the target thread ID, workspace path, verification commands already run, and exact remaining work when handing off between sessions.
3. Bound every wait and log read with explicit limits so orchestration loops remain fail-closed.
4. Stop a running turn before starting conflicting edits in the same workspace.
