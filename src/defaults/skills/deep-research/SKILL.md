---
name: deep-research
description: Run systematic multi-angle web research and write cited, evidence-backed reports.
when_to_use: Multi-angle web research, market or tech comparisons, and cited reports; not quick lookups.
license: MIT
---

# Deep Research

## Overview

Use this methodology for thorough web research when claims need external verification, source comparison, or synthesis across multiple dimensions. Rely on supplied material and established knowledge when external lookup adds no value.

## When to Use

### Research Questions
- Deep explanations, investigations, or comparisons across multiple technologies, markets, or policies
- Questions requiring current, multi-source evidence where a single web search is insufficient
- Disputed or evolving topics that require independent corroboration

### Pre-Research for Deliverables
- Presentations, UI/product design briefs, technical reports, documentation, or multimedia scripts that depend on current real-world facts and examples

## Core Principle

Scale research effort to freshness, uncertainty, consequence, and scope. One authoritative primary source can settle a narrow factual question; broad or disputed claims require independent checks. Stop once requested claims have sufficient support and disclose remaining gaps.

## Research Methodology

### Phase 1: Broad Exploration

1. **Initial Survey**: Search the main topic to map the landscape.
2. **Identify Dimensions**: Break the topic into subtopics, angles, and open questions.
3. **Map Perspectives**: Record competing viewpoints, stakeholders, and primary sources.

Example:
```text
Topic: "AI in healthcare"
Initial searches:
- "AI healthcare clinical adoption"
- "artificial intelligence medical diagnosis accuracy"
- "healthcare AI regulatory guidance"

Identified dimensions:
- Diagnostic imaging (radiology, pathology)
- Clinical decision support
- Administrative workflow automation
- Remote patient monitoring
- Regulatory and compliance framework
- Safety, bias, and clinical validation limits
```

### Phase 2: Deep Dive

For each important dimension:

1. **Targeted Queries**: Search with precise domain terms.
2. **Multiple Phrasings**: Combine official names, metrics, and alternative terms.
3. **Read Full Sources**: Use `web_fetch` to read high-value sources in full rather than relying on snippets.
4. **Follow Citations**: When a report cites a primary study, dataset, or standard, search and inspect that primary source.

### Phase 3: Diversity and Validation

Balance evidence across information types:

| Information Type | Purpose | Example Query Modifiers |
|-----------------|---------|-------------------------|
| **Facts & Data** | Concrete evidence | "statistics", "benchmark", "dataset", "market size" |
| **Case Studies** | Real-world outcomes | "case study", "production deployment", "postmortem" |
| **Expert Analysis** | Domain authority | "technical analysis", "interview", "commentary" |
| **Trends & Outlook** | Current trajectory | "trends", "roadmap", "forecast" |
| **Comparisons** | Context and alternatives | "vs", "comparison", "tradeoffs" |
| **Limits & Critiques** | Balanced assessment | "limitations", "criticism", "failure modes" |

### Phase 4: Synthesis Check

Before writing the deliverable, verify:

- [ ] Core dimensions needed for the request are covered
- [ ] Key primary sources were fetched and read beyond snippets
- [ ] Concrete numbers, examples, and authoritative viewpoints are recorded
- [ ] Limitations, tradeoffs, and opposing views are included
- [ ] Dates and versions reflect current data

Investigate material evidence gaps, skip irrelevant items, and state unresolved limits clearly.

## Search Strategy

### Effective Query Patterns

```text
# Add concrete context instead of bare keywords
Bad:  "AI trends"
Good: "enterprise AI adoption survey 2026"

# Target authoritative formats
"[topic] research paper"
"[topic] benchmark report"
"[topic] specification"

# Use actual current date qualifiers rather than hardcoded past years
"[topic] 2026"
"[topic] latest release"
```

### Temporal Precision

Match date granularity in queries to the user's timeframe using the actual current date from the session context:

| User Intent | Granularity | Example Query |
|-------------|-------------|---------------|
| "today / just released" | **Month + Day + Year** | `"release notes March 12 2026"` |
| "this week" | **Week range** | `"industry releases week of March 9 2026"` |
| "recently / latest" | **Month + Year** | `"model releases March 2026"` |
| "this year / trends" | **Year** | `"software architecture trends 2026"` |

- Try numeric dates, written month names, and relative phrasing across parallel searches when freshness matters.
- Never fall back to year-only queries when same-day or same-week precision is needed.

### Escalating from `web_fetch` to Browser Tools

Keep broad multi-source discovery on fast `web_search` and `web_fetch` calls. Static articles, documentation, papers, and news do not need browser automation.

Escalate selectively to EasyHub's browser tools (such as `browser-use` / browser automation) only when:
- `web_fetch` returns an empty shell, client-rendered app, or challenge page that requires JavaScript execution and the research question depends on that page's interactive tables, charts, or filters;
- The source requires switching tabs, applying filters, or inspecting a rendered visualization;
- The target data is truncated and no static mirror, API, or direct file download exists.

When escalating:
- Limit browser use to the specific high-value URLs that genuinely need interaction.
- Prefer text or accessibility inspection first; capture screenshots only when visual verification of charts or layouts is necessary.
- If a page requires sign-in or presents a CAPTCHA/bot gate, stop and ask the user to supply the source or take over rather than trying to bypass controls.

## Quality Bar

Research is ready to synthesize when you can answer with citations:
- What are the verified facts, metrics, and dates?
- What are 2-3 concrete real-world examples or deployments?
- What do primary authors or domain experts report?
- What are the main tradeoffs, criticisms, and open limitations?
- Why does this matter now?

## Common Mistakes to Avoid

- Relying solely on search snippets without reading primary pages
- Investigating only one angle of a multi-faceted question
- Omitting contradictory evidence or known failure modes
- Mixing outdated statistics with current claims without noting dates
- Presenting unsupported inferences as verified facts

## Output

Deliver a structured, cited response or save the report to a workspace file using `write` when the user asks for a standalone document. Ground every factual claim in the inspected sources and note any unresolved gaps.
