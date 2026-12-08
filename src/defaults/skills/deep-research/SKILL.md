---
name: deep-research
description: Conduct structured multi-source web research and write cited, evidence-backed reports.
when_to_use: Multi-source web research, comparisons, and cited reports; not quick single lookups.
license: Apache-2.0
---

# Deep Research

Plan, investigate, corroborate, and synthesize multi-source web research using EasyHub's search, fetch, and browser tools. Scale investigation depth to uncertainty, freshness requirements, and decision impact.

## Scope & Triggering

Use this workflow when a single lookup cannot settle the question:
- Multi-dimensional technology, architecture, market, or policy comparisons
- Evolving or contested topics requiring cross-verification across independent primary sources
- Pre-research for technical briefs, reports, presentations, or product decisions

Skip redundant web calls when the prompt already provides complete source material or asks for established textbook concepts.

## Execution Stages

### 1. Landscape Mapping
- Run 2-3 broad queries with `web_search` to identify core dimensions, stakeholders, terminology, and leading primary sources.
- Decompose the topic into concrete sub-questions (metrics, implementation reality, alternatives, constraints, and counter-arguments).

### 2. Primary Source Inspection
- Follow search leads with targeted domain terminology and alternative phrasings.
- Read full primary pages (specifications, release notes, papers, official docs, postmortems) via `web_fetch` rather than summarizing search snippets alone.
- Trace secondary claims back to the underlying dataset, benchmark, or specification whenever possible.

### 3. Triangulation & Counter-Evidence
Cross-check every major claim across distinct source categories:
- **Quantitative evidence**: benchmarks, official telemetry, surveys, pricing tables, release dates
- **Operational experience**: production case studies, migration reports, incident writeups
- **Critical perspectives**: documented limitations, failure modes, competing tradeoffs

### 4. Date Precision
Align query wording to the session's current date instead of hardcoding outdated years:
- Same-day / launch events: include exact month, day, and year
- Recent releases: include month and year
- Broader industry trends: include current year and version identifiers

### 5. Selective Browser Escalation
Stay on fast `web_search` and `web_fetch` for static articles, docs, and papers. Escalate to browser automation only when:
- `web_fetch` returns an empty client-rendered shell or interactive table/chart essential to the question
- Extracting the required view requires tab selection, filtering, or rendered visual inspection

Prefer DOM/text inspection over screenshots unless visual layout matters. Never attempt to bypass logins, paywalls, or bot challenges — stop and ask the user when access requires authentication.

## Deliverable Standards

Before responding, verify:
- Every factual figure, version, and date ties to an inspected source URL
- Both supporting evidence and opposing tradeoffs/limitations appear
- Remaining uncertainties or inaccessible sources are explicitly disclosed

Deliver a concise, cited Markdown report in chat, or write it to the workspace with `write` when the user requests a standalone document.
