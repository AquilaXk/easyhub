---
name: consulting-analysis
description: Build analytical frameworks and write consulting-grade market, financial, or strategy reports.
when_to_use: Market sizing, competitive intelligence, due diligence, or consulting reports.
license: Apache-2.0
---

# Consulting Analysis

Deliver consulting-grade market, competitive, brand, financial, and due-diligence reports grounded strictly in verified evidence. Match the user's language throughout.

## Evidence Discipline

- Never fabricate, estimate, or smooth missing numbers; write "Data not available" whenever a required metric cannot be verified.
- Trace every quantitative claim, table cell, and chart point back to either user-supplied data or a cited external source.

## Stage 1: Analytical Blueprint

1. **Frame the mandate**: Define the core entity, geography, time horizon, segment boundaries, and decision question.
2. **Pick 2-4 complementary lenses**: Avoid redundant overlap. Select from:
   - Macro & strategy: PESTEL, SWOT, Porter's Five Forces, VRIO
   - Market & growth: TAM-SAM-SOM, STP, Product Life Cycle, Ansoff Matrix, BCG Matrix
   - Customer & funnel: Jobs-to-be-Done, AARRR, RFM, Decision Journey
   - Financial & valuation: DuPont decomposition, DCF, Comparable Multiples (EV/EBITDA, P/E, P/S)
   - Industry & competition: Value Chain, Strategic Groups, Capability Benchmarking
3. **Specify each chapter**:
   - Concise numbered subject title (no "Chapter/Part/Section" boilerplate)
   - Core decision question and assigned framework
   - Falsifiable hypotheses to test against evidence
   - Data requirements (`Metric | Type | Suggested Sources | Search Terms | Priority P0/P1/P2 | Window`)
   - Visual plan (chart type, comparison table columns, and `Observation -> Cause -> Implication` flow)
4. **Consolidate data collection**: Merge P0 and P1 data items into a deduplicated collection checklist and execute it with `deep-research`, `web_search`, `web_fetch`, or `xlsx`.

## Stage 2: Report Authoring

1. **Audit inputs**: Check every P0 requirement against collected evidence and disclose gaps explicitly.
2. **Build visual anchors first**: Generate charts from verified figures (or fall back to Markdown comparison tables when charting is unavailable or sparse).
3. **Draft every sub-section in three beats**:
   - Visual anchor (chart image or summary metric table)
   - Structured comparison table across peers, periods, or segments
   - Integrated narrative (`Observation -> Cause -> Implication`) distinguishing correlation from causation and tying recommendations directly to evidence
4. **Enforce document layout**:
   - Order: `# Report Title` -> `Abstract` -> `1. Introduction` -> `2..N. Body` -> `N+1. Conclusion` -> `N+2. References`
   - Keep headings crisp and analytical (avoid sensational terms like "Secrets" or "Unlocking"), use comma thousands separators (`1,000`), and bold pivotal figures.
   - Write the Conclusion as neutral synthesis prose with no bullet points and no ungrounded new recommendations.
   - Include complete References matching every inline citation.

## Supporting Reference

- `references/templates-and-examples.md` — concise Markdown skeleton for Stage 1 blueprints and Stage 2 reports.
