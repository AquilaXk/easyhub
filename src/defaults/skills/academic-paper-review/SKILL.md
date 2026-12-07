---
name: academic-paper-review
description: Review academic papers and preprints for methodology, validity, and novelty.
when_to_use: Peer review, critique, or referee evaluation of an academic paper or manuscript.
license: MIT
---

# Academic Paper Review

## Overview

Produce structured, peer-review-grade evaluations of academic papers, preprints, and technical manuscripts following top-venue review standards (NeurIPS, ICML, ACL, Nature, IEEE). Every judgment must be grounded in specific evidence from the paper itself.

## Core Capabilities

- Read and analyze papers from local files (PDF, Markdown, text) or fetched URLs (arXiv, DOI, journal pages)
- Evaluate soundness, novelty, experimental rigor, statistical validity, reproducibility, and scalability
- Contextualize claims against related literature via targeted web search
- Separate fatal or major flaws from minor presentation issues
- Provide constructive, actionable recommendations and questions for authors

## When to Use

- User supplies a paper URL, arXiv link, DOI, or local PDF/manuscript
- User asks to review, critique, referee, or evaluate a research paper
- User wants strengths, weaknesses, methodology assessment, or submission readiness feedback

## Review Methodology

### Phase 1: Paper Comprehension

Read the full accessible text before forming judgments.

#### Step 1.1: Record Metadata

| Field | Description |
|-------|-------------|
| **Title** | Full paper title |
| **Authors** | Author list and affiliations |
| **Venue / Status** | Publication venue, preprint server, or submission status |
| **Year** | Publication or submission year |
| **Domain** | Research field and subfield |
| **Paper Type** | Empirical, theoretical, survey, systems, or position paper |

#### Step 1.2: Deep Reading Pass

1. **Abstract & Introduction** — Claimed contributions and motivation
2. **Related Work** — Positioning relative to prior art
3. **Methodology** — Formulation, architecture, proofs, or study design
4. **Experiments & Results** — Datasets, baselines, ablations, metrics, and variance
5. **Discussion & Limitations** — Self-identified constraints and failure modes
6. **Conclusion** — Alignment between concluded claims and presented evidence

#### Step 1.3: Claims-to-Evidence Mapping

List each main claim explicitly:

```text
Claim 1: [Specific claimed contribution or finding]
Evidence: [Exact section, table, figure, or theorem supporting it]
Strength: [Strong / Moderate / Weak]
```

### Phase 2: Critical Analysis

#### Step 2.1: Literature Context Search

Use `web_search` and `web_fetch` to verify positioning in the current literature:

```text
Search patterns:
- "[paper topic] state of the art [current year]"
- "[key method name] benchmark comparison"
- "[specific technique] limitations"
- "survey [research area] recent advances"
```

#### Step 2.2: Methodology Assessment Rubric

| Criterion | Key Questions | Rating |
|-----------|---------------|--------|
| **Soundness** | Is the method technically correct? Any logical or mathematical gaps? | 1-5 |
| **Novelty** | What is genuinely new versus incremental recombination? | 1-5 |
| **Reproducibility** | Are hyperparameters, prompts, code, data, and seeds sufficient to reproduce? | 1-5 |
| **Experimental Design** | Are baselines fair, ablations adequate, and datasets appropriate? | 1-5 |
| **Statistical Rigor** | Are confidence intervals, error bars, significance tests, or multi-seed runs reported? | 1-5 |
| **Scalability** | Are compute, memory, latency, or sample costs quantified? | 1-5 |

#### Step 2.3: Contribution Significance Scale

| Level | Criteria |
|-------|----------|
| **Landmark** | New paradigm or widely applicable breakthrough |
| **Significant** | Clear advance over state of the art backed by solid evidence |
| **Moderate** | Valid, useful contribution with bounded scope or limitations |
| **Marginal** | Small gain or narrow applicability |
| **Below threshold** | Fundamental flaws or insufficient evidence |

#### Step 2.4: Grounded Strengths and Weaknesses

For each item, cite:
- **What**: Specific observation
- **Where**: Exact section, equation, table, or figure
- **Why it matters**: Impact on the paper's claims or practical utility

### Phase 3: Review Synthesis

Assemble the review using this structure:

```markdown
# Paper Review: [Paper Title]

## Paper Metadata
- **Authors**: [Author list]
- **Venue**: [Venue or preprint server]
- **Year**: [Year]
- **Domain**: [Field]
- **Paper Type**: [Empirical / Theoretical / Survey / Systems / Position]

## Executive Summary
[2-3 paragraphs covering core contribution, approach, main findings, and overall verdict.]

## Summary of Contributions
1. [First claimed contribution]
2. [Second claimed contribution]

## Strengths
### S1: [Concise title]
[Evidence with section/figure/table references and why it matters.]

## Weaknesses
### W1: [Concise title]
[Evidence with exact references, impact on claims, and concrete remediation.]

## Methodology Assessment
| Criterion | Rating (1-5) | Assessment |
|-----------|:---:|------------|
| Soundness | X | [Justification] |
| Novelty | X | [Justification] |
| Reproducibility | X | [Justification] |
| Experimental Design | X | [Justification] |
| Statistical Rigor | X | [Justification] |
| Scalability | X | [Justification] |

## Questions for the Authors
1. [Specific question resolving a technical ambiguity]
2. [Question about design choices, ablations, or generalizability]

## Minor Issues
- [Notation inconsistencies, typos, unclear figures, missing citations]

## Literature Positioning
[Relation to current state of the art, fairness of comparisons, missing key citations.]

## Recommendations
**Overall Assessment**: [Accept / Weak Accept / Borderline / Weak Reject / Reject]
**Confidence**: [High / Medium / Low] — [Justification]
**Contribution Level**: [Landmark / Significant / Moderate / Marginal / Below threshold]

### Actionable Suggestions
1. [Concrete improvement]
2. [Concrete improvement]
```

## Review Principles

- **Be specific and constructive**: Cite exact sections and propose concrete fixes instead of vague criticism.
- **Evaluate on merit**: Never judge by author reputation or affiliation; flag dataset bias or dual-use risks objectively.
- **Adapt by paper type**: Emphasize proofs and bounds for theory; baselines and ablations for empirical work; taxonomy and coverage for surveys; architecture and deployment evidence for systems papers.
- **Avoid common pitfalls**: Review the submitted paper rather than a different paper you wish existed; avoid demanding disproportionate experiments; never provide a bare summary without critique.

## Quality Checklist

- [ ] Entire accessible manuscript was read
- [ ] Major claims are mapped against presented evidence
- [ ] At least 3 strengths and 3 weaknesses cite concrete locations
- [ ] Methodology table includes ratings and justifications
- [ ] Author questions address genuine technical ambiguities
- [ ] Related literature was checked via search when appropriate
- [ ] Overall verdict matches the severity of identified weaknesses
- [ ] Unchecked parts (paywalled text, unverified appendix proofs) are disclosed

## Output

Return the Markdown review directly in chat, or save it to the workspace (for example `review-<paper-slug>.md`) with `write` when the user asks for a file artifact. Combine with `deep-research` when broader field context is requested.
