---
name: consulting-analysis
description: Design analytical frameworks and write consulting-grade market or industry reports.
when_to_use: Market analysis, competitive intelligence, due diligence, or structured consulting reports.
license: MIT
---

# Consulting Analysis

## Overview

Produce structured, consulting-grade analytical reports across market analysis, consumer insights, brand strategy, financial analysis, industry research, competitive intelligence, and investment due diligence.

This skill operates in two phases:
1. **Phase 1 — Analysis Framework**: Given a research subject and scope, design a chapter skeleton, select complementary analytical frameworks, specify per-chapter data requirements, and plan charts and comparison tables.
2. **Phase 2 — Report Generation**: Synthesize collected data, search findings, and chart artifacts into an authoritative, evidence-backed Markdown report.

Match the output language to the user's request.

## Data Authenticity Protocol

All metrics, tables, and charts MUST come strictly from provided data summaries or verified external search findings.
- **No fabrication**: Never invent, interpolate, or smooth missing figures. State "Data not available" when a metric is missing.
- **Full traceability**: Every quantitative claim and visual must trace back to a specific input record or cited source.

## Phase 1: Analysis Framework Generation

### Step 1.1: Scope and Domain Mapping

Identify the core entity, scope (geography, timeframe, segment), and domain:

| Domain | Typical Dimensions |
|--------|--------------------|
| **Market Analysis** | Market size, growth rate, segmentation, drivers, competitive landscape, demand profile |
| **Brand Analysis** | Positioning, share, perception, channel strategy, peer comparison |
| **Consumer Insights** | Demographics, purchase journey, unmet needs, usage scenarios |
| **Financial Analysis** | Macro backdrop, industry trends, fundamentals, profitability, valuation, risks |
| **Industry Research** | Value chain, scale, competition, regulation, technology trajectory, entry barriers |
| **Due Diligence** | Business model, unit economics, governance, market headroom, downside risks |
| **Competitive Intelligence** | Peer set, capability matrix, SWOT, differentiation, strategic moves |

### Step 1.2: Select 2-4 Complementary Frameworks

Choose complementary, data-feasible models rather than stacking overlapping frameworks:

- **Strategic & Macro**: SWOT, PESTEL, Porter's Five Forces, VRIO
- **Market & Growth**: TAM-SAM-SOM, Product Life Cycle (PLC), STP, BCG Matrix, Ansoff Matrix
- **Consumer & Behavior**: Consumer Decision Journey, AARRR Funnel, RFM Segmentation, Jobs-to-be-Done (JTBD)
- **Financial & Valuation**: DuPont Analysis, DCF, Comparable Multiples (P/E, EV/EBITDA, P/S), EVA
- **Competitive & Industry**: Benchmarking, Strategic Group Mapping, Value Chain Analysis, Blue Ocean Value Curve, GE-McKinsey Matrix

Map each selected framework explicitly to the chapters that apply it.

### Step 1.3: Build Chapter Skeleton and Data Requirements

For each chapter, specify:
1. **Chapter Title** — concise, numbered, subject-based (no "Chapter/Part/Section" prefixes)
2. **Analysis Objective** — exact decision question the chapter answers
3. **Analysis Logic** — chosen framework and reasoning steps
4. **Competing Hypotheses** — falsifiable hypotheses to test against evidence
5. **Data Requirements Table** — `Data Metric | Data Type | Suggested Sources | Search Keywords | Priority (P0/P1/P2) | Time Range`
6. **Visualization & Content Plan** — chart type, X/Y mapping, comparison table columns, and `What -> Why -> So What` outline

Consolidate all P0 and P1 items into a deduplicated **Data Collection Task List** at the end of the framework.

### Phase 1 -> Phase 2 Handoff

Use research and data skills (such as `deep-research`, `web_search`, `web_fetch`, or `xlsx`) to execute the P0/P1 data collection tasks and assemble:
- **Data Summary**: Verified metrics and qualitative findings organized by chapter
- **Chart Files**: Generated charts (via `visualize` or `image` tools when needed)
- **External Search Findings**: Source titles, URLs, and dates for citations

## Phase 2: Report Generation

### Step 2.1: Validate Inputs

Confirm the Analysis Framework and Data Summary are present and cross-check every P0 data requirement. Explicitly flag any missing P0 metrics in the report instead of filling gaps with estimates.

### Step 2.2: Prepare Visual Anchors

If charts were not pre-generated and visualization tools are available, produce all planned P0 charts first using only verified Data Summary figures. When charting is unavailable or data is sparse, use Markdown comparison tables as the primary visual anchor.

### Step 2.3: Draft Chapters

Structure every sub-chapter as **Visual Anchor -> Data Contrast -> Integrated Analysis**:
1. **Visual Evidence**: Embed verified chart (`![Description](path)`) or lead with a structured metric table.
2. **Data Contrast Table**: Compare peers, periods, or segments using exact source numbers.
3. **Integrated Narrative (`What -> Why -> So What`)**:
   - State observed facts first.
   - Distinguish correlation from causation; label hypotheses explicitly and test alternative explanations.
   - Tie recommendations strictly to supporting commercial or behavioral evidence.
   - Close each sub-chapter with a synthesizing paragraph (and an optional blockquote takeaway when warranted).

### Step 2.4: Structure and Formatting Rules

Follow the exact section order and examples in `references/templates-and-examples.md`:

```text
Abstract -> 1. Introduction -> 2...N. Body Chapters -> N+1. Conclusion -> N+2. References
```

- Start immediately with `# Report Title` (no preamble) and avoid horizontal rules (`---`) inside the report body.
- Use standard numbering (`1.`, `1.1`) without "Chapter", "Part", or "Section" prefixes, and avoid sensational wording ("Decoding", "Secrets", "Unlocking", "DNA").
- Format thousands with standard commas (`1,000`) and bold key metrics and findings.
- Write the **Conclusion** in neutral, objective prose (no bullet points, no new recommendations).
- Always include a complete **References** section (GB/T 7714-2015 or the requested citation style) with inline Markdown links for web sources.

## Quality Checklist

- [ ] Every number, table, and chart matches the input Data Summary or verified sources
- [ ] Missing P0 metrics are explicitly disclosed rather than estimated
- [ ] Section order matches `Abstract -> Introduction -> Body -> Conclusion -> References`
- [ ] Every sub-chapter follows Visual Anchor -> Data Contrast -> Integrated Analysis
- [ ] Causal claims are supported by evidence or explicitly labeled as hypotheses
- [ ] References section is complete and matches inline citations

## Resources

- `references/templates-and-examples.md` — read when drafting the Phase 1 Analysis Framework or Phase 2 Final Report for exact Markdown templates and an illustrative end-to-end example.
