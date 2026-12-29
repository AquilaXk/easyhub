---
title: Conversations, Checkpoints, Fork & Goals
description: Control reply verbosity, roll back edits with checkpoints, fork parallel branches, track multi-step goals, and inspect background compaction.
sidebar:
  order: 3
---

EasyHub structures every coding session so you can iterate rapidly, undo risky changes cleanly, branch explorations, and keep long sessions well within your model's context budget.

## Reply styles: Full vs Concise

Choose how much prose EasyHub writes alongside code and tool output:

- **Full**: Detailed explanations, design rationale, trade-offs, and step-by-step verification notes. Ideal for code reviews, onboarding, and architectural exploration.
- **Concise**: Short, direct status updates focused on diffs, commands, and test results. Reduces reading overhead and output tokens during fast edit-test loops.

Switch reply styles anytime from the composer footer or **Settings → Chat**. Changing the style applies immediately to the next turn without resetting conversation history.

## Checkpoints & Undo

Before the agent modifies files on a turn, EasyHub records a lightweight workspace checkpoint tied to that turn in the transcript.

- **Inspect changes**: Expand the turn summary chip to view every file touched during that step.
- **Undo / Restore**: Roll the workspace back to the exact state before a turn if an experiment goes in the wrong direction.
- **Selective recovery**: Restore individual files without discarding unrelated edits you made manually.

For implementation details and recovery guarantees, see [File recovery](/guides/file-recovery/).

## Forking a conversation

When you want to compare two implementations, test a different model, or investigate a side bug without polluting your active context:

1. Hover over any earlier message in the transcript and select **Fork from here**.
2. EasyHub creates a new session containing the exact history up to that message while leaving the original session untouched.
3. Continue each branch independently—even on different models or Git worktrees.

## Goals

For multi-step tasks that span several turns, attach a **Goal** to the session from the composer menu:

- State the target outcome, acceptance criteria, and any non-negotiable constraints.
- EasyHub pins the active goal in the session header and tracks progress items across turns.
- When a session compacts or resumes after a pause, the goal stays pinned in protected context so the agent does not drift off target.

## Background compaction & context inspection

Long sessions accumulate tool outputs, diffs, and intermediate reasoning. EasyHub keeps token usage predictable through automatic **background compaction**:

1. As usage approaches the model's compaction boundary, EasyHub summarizes older turns in the background without blocking your current prompt.
2. Protected context—system rules, pinned goals, active file references, and recent turns—is preserved verbatim.
3. Open the **Context Inspector** from the session toolbar to see the exact token breakdown across system prompt, tool definitions, MCP schemas, and conversation history.

If a session ever hits `TOOL_SURFACE_EXCEEDS_CONTEXT` or `CONTEXT_OVERFLOW`, open the Context Inspector to spot oversized MCP server schemas or trigger manual compaction (`/compact`).

## Related guides

- [Context efficiency](/guides/context-efficiency/)
- [Context inspection](/guides/context-inspection/)
- [Memory maintenance](/guides/memory-cycles/)
- Korean version: [대화, 체크포인트, 분기 및 목표 (한국어)](/ko/user-guide/conversations-and-goals/)
