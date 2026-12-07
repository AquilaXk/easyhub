---
name: github-deep-research
description: Research GitHub repositories across metadata, commits, issues, and web sources.
when_to_use: Deep analysis, timeline reconstruction, or comparison of an open-source GitHub repo.
license: MIT
---

# GitHub Deep Research

Conduct multi-round research combining EasyHub's built-in `github` tool, `web_search`, and `web_fetch` to produce structured, cited Markdown reports on open-source repositories.

## Research Workflow

- **Round 1 — Repository Inspection (`github` tool)**: Gather repository metadata, README, directory layout, releases, commits, issues, and pull requests.
- **Round 2 — Broad Discovery (`web_search`)**: Identify ecosystem position, official documentation, and primary alternatives.
- **Round 3 — Deep Investigation (`web_search` + `web_fetch`)**: Read architecture docs, design posts, benchmarks, and postmortems in full.
- **Round 4 — Historical Deep Dive (`github` tool)**: Reconstruct milestone timelines from commits, releases, PRs, and issue threads.

## Core Methodology

### Source Prioritization

1. Official repository data, README, docs, and release notes (highest weight)
2. Maintainer design docs, engineering blogs, and changelogs
3. Independent technical analyses and verified benchmarks
4. Community discussions (issues, discussions, forums) for adoption and pain points

### Round 1: GitHub Tool Inspection

Use EasyHub's built-in `github` tool (and `web_fetch` on `https://github.com/<owner>/<repo>` or raw documentation pages when needed) to inspect:
- Repository metadata (description, license, stars, forks, open issues, default branch, languages, timestamps)
- `README.md` and top-level directory tree (note if a tree listing is truncated and inspect subdirectories before drawing conclusions)
- Recent releases, commit history, and active contributors
- Open and closed issues (distinct from pull requests) and key pull requests that shaped architecture

### Round 2: Discovery (3-5 `web_search` queries)

- Map the project's purpose, maintainers, and official site
- Identify 2-4 comparable competing projects or upstream dependencies

### Round 3: Deep Investigation (`web_search` + `web_fetch`)

- Verify technical architecture, runtime stack, and extension points
- Fetch full primary articles and docs rather than relying on search snippets
- Capture concrete metrics, benchmarks, and documented tradeoffs

### Round 4: Chronological and Community Synthesis

- Anchor dates to actual release tags, commits, and merged PRs rather than secondary blog summaries
- Separate verified repository facts from community opinions or speculation

## Report Structure

Use the template in `assets/report_template.md`:

1. **Metadata Block** — Date, confidence level, repository summary
2. **Executive Summary** — Concise overview with key verified metrics
3. **Chronological Timeline** — Phased history anchored to releases and PRs
4. **Architecture & Key Analysis** — Technical deep dives with Mermaid diagrams where helpful
5. **Metrics & Comparative Analysis** — Structured comparison tables against peers
6. **Strengths & Areas for Improvement** — Balanced, evidence-backed critique
7. **Sources & Confidence Assessment** — Categorized references and claim confidence tiers
8. **Methodology** — Scope, depth, and any data limitations

## Confidence Scoring

| Confidence | Criteria |
|------------|----------|
| **High (90%+)** | Official repository data, docs, release history, or multiple corroborating primary sources |
| **Medium (70-89%)** | Single reliable technical source or recent secondary reporting |
| **Low (50-69%)** | Community commentary, unverified claims, or older material |

## Best Practices

1. Start from primary repository evidence (`github` tool) before reading commentary.
2. Verify milestone dates against commits, tags, and PR merge dates.
3. Triangulate non-trivial claims across at least two independent sources.
4. Surface contradictions and known limitations explicitly.
5. Attach inline Markdown citations (`[Title](URL)`) immediately after external claims.

## Output

Write the finished report to the workspace as `research-<repo>-<YYYYMMDD>.md` using `write` when the user asks for a file artifact, or present it directly in chat. Match the user's requested language.
