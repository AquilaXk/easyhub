# BibTeX Citation Template

Adapt sections and length to the request and available evidence. Paper names below illustrate syntax only; include them only if they belong to the selected corpus.

Use this template when the user requests BibTeX, LaTeX, or machine-readable bibliography entries.

## Entry Type Selection

- Use `@article` for verified journal articles and `@inproceedings` for verified conference papers with confirmed venue metadata. Never invent venue names.
- Use `@misc` for known arXiv preprints without verified publication venue metadata.

## Citation Format Rules

```bibtex
@misc{citekey,
  author        = {LastName1, FirstName1 and LastName2, FirstName2},
  title         = {Title of the Paper},
  year          = {YYYY},
  eprint        = {ARXIV_ID},
  archivePrefix = {arXiv},
  primaryClass  = {PRIMARY_CATEGORY},
  url           = {https://arxiv.org/abs/ARXIV_ID}
}
```

Field rules:
- **Cite key**: `<firstauthorlast><year><firstwordoftitle>`, lowercase alphanumeric, unique within the report.
- **`author`**: `LastName, FirstName and LastName, FirstName` separated by literal ` and `. Escape or brace-wrap non-ASCII characters (for example `{\L}ukasz`).
- **`title`**: Wrap acronyms or proper nouns in double braces to preserve capitalization (e.g. `{{BERT}: ...}`).
- **`eprint`**: Bare arXiv ID without `arXiv:` prefix or version suffix.
- **`primaryClass`**: First arXiv category from the paper metadata (e.g. `cs.CL`).

## Report Structure

Use `\cite{key}` inline in the Markdown report and provide the complete `.bib` entries inside a fenced `bibtex` code block at the end:

```markdown
# Systematic Literature Review: [Topic]

**Date**: [YYYY-MM-DD]
**Papers surveyed**: [N]
**Scope**: [arXiv queries, category, date window]
**Citation format**: BibTeX

## Executive Summary
[Supported findings with \cite{key} citations.]

## Methodology
[Exact queries, dates, caps, screening, deduplication, and abstract vs. full-text scope.]

**Limitations of this review**: [Coverage limits, arXiv-only scope, unverified venue status.]

## Themes
### Theme 1: [Theme Name]
[Cross-paper synthesis with \cite{key} citations.]

## Convergences and Disagreements
**Convergences**: [Corroborated findings.]
**Disagreements**: [Documented conflicts and conditions.]

## Gaps and Open Questions
[Recurring limitations.]

## Per-Paper Annotations
### \cite{citekey} — "[Title]" ([Year])
**Research question**: [1 sentence]
**Methodology**: [1-2 sentences]
**Key findings**:
- [Supported finding]
**Limitations**: [1-2 sentences]

## BibTeX Bibliography
[Include all @misc/@article/@inproceedings entries inside a fenced bibtex code block.]
```

## Verification Checklist

- [ ] Entry types match verified publication status (`@misc` for unverified preprints)
- [ ] Cite keys are unique and follow `<firstauthorlast><year><firstword>`
- [ ] Authors use ` and ` separators and properly escaped special characters
- [ ] `eprint` holds the bare arXiv ID and `primaryClass` holds the primary category
- [ ] Every `\cite{key}` in prose matches an entry in the BibTeX block
