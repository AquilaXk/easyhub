---
title: Harness, Workflows, Skills & MCP Servers
description: Customize project rules, automate recurring pipelines with workflows, load reusable skills, and connect Model Context Protocol (MCP) servers.
sidebar:
  order: 4
---

EasyHub's harness layer lets you encode team standards, repeatable engineering routines, and external tool integrations directly in your repository or user profile.

## Harness configuration

EasyHub loads project and user instructions deterministically at session start:

- **Project instructions**: Place an `AGENTS.md` (or configured instruction file) at your repository root to specify coding conventions, test commands, forbidden patterns, and directory boundaries.
- **Scoped overrides**: Subdirectory instruction files refine rules for specific packages or apps without bloating the root prompt.
- **Runtime settings**: Configure approval defaults, compaction headroom, language servers, and provider policies in EasyHub settings or project config files.

Every active instruction source is visible inside the **Context Inspector**, so you can verify exactly what the model sees.

## Workflows

Workflows package multi-step procedures—such as release verification, migration checklists, or structured code reviews—into repeatable commands you can trigger from the composer (`/workflow-name`):

- Store shared workflows under your project's workflow directory or personal data directory.
- Declare clear frontmatter (`name`, `description`) and ordered execution steps.
- EasyHub ships with a built-in **Default** workflow and lets you switch or revert customized workflow packs cleanly.

## Skills

Skills are focused, on-demand instruction modules (`SKILL.md`) that teach the agent how to perform specialized tasks (database indexing, Gradle troubleshooting, browser automation, document verification) without loading every guide into every session:

- **Lazy loading**: Only lightweight skill titles and triggers sit in the initial context; the full `SKILL.md` body loads only when relevant.
- **Composable**: Combine project-local skills with personal skills across repositories.
- **Inspectable**: Review installed skills and toggle them on or off in **Extensions → Skills**.

## MCP servers

EasyHub supports the **Model Context Protocol (MCP)** so agents can query databases, issue trackers, documentation indexes, and internal APIs through standardized tool servers.

### Adding an MCP server

1. Open **Extensions → MCP Servers** and choose **Add server**.
2. Pick a transport:
   - **stdio**: Local command, arguments, working directory, and environment variables.
   - **Streamable HTTP / SSE**: Remote endpoint URL and optional headers.
3. Save and click **Test connection** to verify tool discovery.

### Managing tool-surface budget

Each enabled MCP server contributes its tool schemas to the model's fixed per-request context overhead:

- Enable only the MCP servers needed for the current project or session.
- Inspect per-server token footprints in the **Context Inspector**.
- If a server fails to launch (`MCP_SPAWN_FAILED`) or hangs (`MCP_TIMEOUT`), EasyHub shows a localized summary alongside the raw stderr/diagnostic output under **Show details**.

### Security boundaries for MCP tools

- MCP write actions follow EasyHub's standard approval policy—destructive or external side effects prompt for explicit confirmation unless you allow them deliberately.
- Store credentials in local environment variables or EasyHub's secret store rather than hardcoding tokens into tracked repository files.

## Related guides

- [Dynamic language servers](/guides/language-servers/)
- [Code tidy](/guides/code-tidy/)
- Korean version: [하네스, 워크플로우, 스킬 및 MCP 서버 (한국어)](/ko/user-guide/harness-workflows-skills-mcp/)
