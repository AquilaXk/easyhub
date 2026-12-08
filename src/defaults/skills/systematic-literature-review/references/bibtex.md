# BibTeX Citation Guide (arXiv Corpus)

## Entry Type Rules
- Use `@misc` for unverified arXiv preprints (include `eprint`, `archivePrefix = {arXiv}`, and `primaryClass` when present).
- Use `@inproceedings` or `@article` only when the published venue metadata was explicitly verified.

## Citation Key Convention
`<firstAuthorSurnameLower><YYYY><firstSignificantTitleWordLower>` (append `a`, `b`, ... on collisions).

## Preprint Template
```bibtex
@misc{smith2025retrieval,
  title         = {Title Preserving Acronyms Like {LLM} and {RAG}},
  author        = {Alice Smith and Bob Lee},
  year          = {2025},
  eprint        = {2501.01234},
  archivePrefix = {arXiv},
  primaryClass  = {cs.CL},
  url           = {https://arxiv.org/abs/2501.01234}
}
```

Preserve exact author lists, years, and arXiv IDs from the fetched Atom XML.
