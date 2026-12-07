# APA 7th Edition Citation Template

Adapt sections and length to the request and available evidence. Paper names below illustrate citation syntax only; include them only if they belong to the selected corpus. Describe only searches, screening, reading, and delegation that actually occurred.

Use this template when the user requests APA format or does not specify a citation style.

## Citation Format Rules

### In-Text Citations

- **Single author**: `(Vaswani, 2017)` or `Vaswani (2017) showed that...`
- **Two authors**: `(Vaswani & Shazeer, 2017)` — use `&` inside parentheses, "and" in running prose.
- **Three or more authors**: `(Vaswani et al., 2017)` — use `et al.` from the first citation onward.
- **Multiple citations**: `(Devlin et al., 2018; Vaswani et al., 2017)` — alphabetical order, separated by semicolons.

### Reference Entry for arXiv Preprints

```text
Author, A. A., Author, B. B., & Author, C. C. (Year). Title of the paper. arXiv. https://arxiv.org/abs/ARXIV_ID
```

Example:

```text
Vaswani, A., Shazeer, N., Parmar, N., Uszkoreit, J., Jones, L., Gomez, A. N., Kaiser, Ł., & Polosukhin, I. (2017). Attention is all you need. arXiv. https://arxiv.org/abs/1706.03762
```

- **Authors**: `LastName, FirstInitial.` joined with commas and `&` before the final author (for 21+ authors, list the first 19, then `...`, then the final author).
- **Year**: Publication year in parentheses.
- **Title**: Sentence case.
- **Source**: Literal `arXiv.` followed by the `https://arxiv.org/abs/<id>` URL (use a DOI only when formally published in a venue with a verified DOI).

## Report Structure

```markdown
# Systematic Literature Review: [Topic]

**Date**: [YYYY-MM-DD]
**Papers surveyed**: [N]
**Scope**: [arXiv queries, category, date window]
**Citation format**: APA 7th edition

## Executive Summary
[Supported findings and material uncertainty.]

## Methodology
[Exact queries, dates, caps, screening, deduplication, and abstract vs. full-text scope.]

**Limitations of this review**: [Coverage limits, arXiv-only scope, unverified venue status.]

## Themes
### Theme 1: [Theme Name]
[Cross-paper synthesis with APA in-text citations.]

## Convergences and Disagreements
**Convergences**: [Corroborated findings.]
**Disagreements**: [Documented conflicts and conditions.]

## Gaps and Open Questions
[Recurring limitations from the extracted corpus.]

## Per-Paper Annotations
### [First Author et al. (Year)]
**Research question**: [1 sentence]
**Methodology**: [1-2 sentences]
**Key findings**:
- [Supported finding]
**Limitations**: [1-2 sentences]

## References
[Alphabetical APA 7th list matching every in-text citation and annotation.]
```

## Verification Checklist

- [ ] Every surveyed paper appears in both Per-Paper Annotations and References
- [ ] Every in-text citation matches a reference entry
- [ ] Authors use `LastName, FirstInitial.` format and list is alphabetized
- [ ] Titles are in sentence case and URLs use `https://arxiv.org/abs/...`
