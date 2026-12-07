# IEEE Citation Template

Adapt sections and length to the request and available evidence. Paper names below illustrate citation syntax only; include them only if they belong to the selected corpus.

Use this template when the user targets an IEEE conference or journal or requests IEEE citations. References are numbered in order of first appearance in the text.

## Citation Format Rules

### In-Text Citations

- **Single reference**: `[1]`
- **Multiple references**: `[1], [3], [5]` or `[1]-[3]`
- **Author attribution**: `Vaswani et al. [1] introduced...`

### Reference Entry for arXiv Preprints

```text
[N] A. A. Author, B. B. Author, and C. C. Author, "Title of the paper," arXiv:ARXIV_ID, Year.
```

Example:

```text
[1] A. Vaswani, N. Shazeer, N. Parmar, J. Uszkoreit, L. Jones, A. N. Gomez, Ł. Kaiser, and I. Polosukhin, "Attention is all you need," arXiv:1706.03762, 2017.
```

- **Authors**: `FirstInitial. LastName`; for more than 6 authors, `FirstInitial. LastName et al.` is permitted.
- **Title**: Double quotes, sentence case.
- **Source**: `arXiv:<bare_id>` followed by the 4-digit year (use verified venue details only if confirmed).

## Report Structure

```markdown
# Systematic Literature Review: [Topic]

**Date**: [YYYY-MM-DD]
**Papers surveyed**: [N]
**Scope**: [arXiv queries, category, date window]
**Citation format**: IEEE

## Executive Summary
[Supported findings using bracketed numeric citations assigned in order of first appearance.]

## Methodology
[Exact queries, dates, caps, screening, deduplication, and abstract vs. full-text scope.]

**Limitations of this review**: [Coverage limits, arXiv-only scope, unverified venue status.]

## Themes
### Theme 1: [Theme Name]
[Cross-paper synthesis reusing assigned bracketed numbers.]

## Convergences and Disagreements
**Convergences**: [Findings corroborated across multiple cited papers.]
**Disagreements**: [Documented conflicts and conditions.]

## Gaps and Open Questions
[Recurring limitations with citations.]

## Per-Paper Annotations
### [1] [First Author et al., "Title" (Year)]
**Research question**: [1 sentence]
**Methodology**: [1-2 sentences]
**Key findings**:
- [Supported finding]
**Limitations**: [1-2 sentences]

## References
[Numbered list in exact order of first appearance.]
```

## Verification Checklist

- [ ] Numbers are assigned strictly in order of first appearance
- [ ] Every bracketed citation matches an entry in References and vice versa
- [ ] Authors use `FirstInitial. LastName`, titles use quotes in sentence case, and arXiv IDs use `arXiv:<bare_id>`
- [ ] Per-Paper Annotations match the References numbering order
