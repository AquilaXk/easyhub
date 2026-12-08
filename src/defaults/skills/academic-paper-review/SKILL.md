---
name: academic-paper-review
description: Critically evaluate academic papers and preprints for rigor, validity, and contribution.
when_to_use: Peer review, critique, or referee evaluation of a single academic paper.
license: Apache-2.0
---

# Academic Paper Review

Deliver evidence-grounded, conference-grade peer reviews of research papers, preprints, and technical manuscripts. Judge the submitted work strictly on its claims, methodology, and presented evidence.

## Input Handling

- Read the full accessible manuscript (local PDF/Markdown/text via workspace tools or remote arXiv/journal pages via `web_fetch`) before writing judgments.
- Record bibliographic metadata: title, authors, venue/preprint status, year, subfield, and paper category (empirical, theoretical, systems, survey, or position).
- Disclose any uninspected sections (paywalled appendices, missing supplementary material, or unverified proofs).

## Evaluation Sequence

### 1. Claim-Evidence Inventory
Map every headline claim in the abstract and introduction to the exact section, theorem, table, or figure that purports to support it. Flag unsupported leaps between experiments and conclusions.

### 2. Literature Verification
Use `web_search` and `web_fetch` selectively to check whether cited baselines are current, fairly configured, and positioned accurately against contemporaneous work.

### 3. Six-Axis Technical Rubric (1-5 Scale)
Score and justify each dimension:
- **Technical Soundness**: correctness of derivations, assumptions, algorithms, and proofs
- **Originality**: genuine conceptual or empirical advance vs incremental recombination
- **Experimental Rigor**: baseline fairness, dataset suitability, and diagnostic ablations
- **Statistical Validity**: error bars, multi-seed variance, confidence intervals, or significance testing
- **Reproducibility**: clarity of hyperparameters, code/data availability, and implementation details
- **Efficiency & Scope**: explicit accounting of compute, memory, latency, and boundary conditions

### 4. Grounded Critique
Every strength and weakness must specify:
- **Observation**: concise statement of the issue or merit
- **Location**: exact section, equation, figure, or table reference
- **Impact**: how it strengthens or weakens the paper's core conclusions (and, for weaknesses, a concrete fix)

Separate major technical flaws from minor editorial or notation issues. Tailor emphasis to the paper type (proofs for theory, ablations for empirical work, systems overhead for systems papers, taxonomy coverage for surveys).

## Review Structure

Organize the output into:
1. **Metadata & Executive Summary** — core problem, approach, key findings, and verdict
2. **Claimed Contributions** — concise numbered list
3. **Strengths** — numbered (`S1`, `S2`, ...) with exact citations
4. **Weaknesses** — numbered (`W1`, `W2`, ...) with exact citations and remediation
5. **Rubric Table** — 6-axis ratings with brief justifications
6. **Questions for Authors** — targeted technical clarifications that could change the verdict
7. **Minor Notes & Literature Context** — typos, notation slips, missing comparisons
8. **Verdict & Confidence** — Accept / Weak Accept / Borderline / Weak Reject / Reject, plus High / Medium / Low confidence and prioritized action items

Return the review directly in chat, or save it with `write` (e.g., `review-<slug>.md`) if requested. Pair with `deep-research` only when broad external field context is requested.
