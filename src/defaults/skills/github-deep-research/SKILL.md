---
name: github-deep-research
description: Investigate GitHub repositories across metadata, history, issues, and external sources.
when_to_use: In-depth repository audits, architecture breakdowns, timeline reconstructions, or OSS comparisons.
license: Apache-2.0
---

# GitHub Deep Research

Combine EasyHub's `github` tool with `web_search` and `web_fetch` to produce structured, primary-source Markdown analyses of open-source repositories.

## Investigation Passes

1. **Primary Repository Pass (`github` tool)**:
   - Inspect repo metadata (license, stars, forks, open issues, default branch, languages, timestamps).
   - Read `README.md` and top-level layout (expand truncated subdirectories before concluding).
   - Review recent releases, commit history, active maintainers, and pivotal PRs/issues (distinguishing issues from PRs).
2. **Ecosystem Mapping (`web_search`)**:
   - Run 3-5 targeted searches to locate official docs, governance, and 2-4 comparable alternatives or upstream dependencies.
3. **Technical Deep Dive (`web_search` + `web_fetch`)**:
   - Read full architecture docs, engineering posts, benchmarks, and postmortems rather than relying on snippets.
   - Extract concrete performance numbers, runtime constraints, and documented tradeoffs.
4. **Timeline & Community Synthesis (`github` tool)**:
   - Anchor every milestone date to actual release tags, commits, or merged PRs instead of secondary blog recaps.
   - Clearly separate verified repository facts from community commentary.

## Evidence Weighting

1. Repository source, tags, releases, and official docs (**High — 90%+**)
2. Maintainer RFCs, changelogs, and verified benchmarks (**High / Medium — 70-89%**)
3. Community discussions, third-party blogs, or older posts (**Low — 50-69%**)

Triangulate non-trivial claims across at least two independent sources, disclose contradictions or gaps, and place inline `[Title](URL)` citations immediately beside external claims.

## Output Layout

Follow `assets/report_template.md`:
1. Metadata summary & confidence tier
2. Executive summary with verified metrics
3. Milestone timeline anchored to tags/PRs
4. Architecture overview (with Mermaid diagram when helpful)
5. Comparative peer table
6. Balanced strengths and improvement areas
7. Categorized sources & methodology limits

Deliver in chat or write `research-<repo>-<YYYYMMDD>.md` via `write` when a file artifact is requested. Match the user's language.
