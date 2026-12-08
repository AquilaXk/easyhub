---
name: systematic-literature-review
description: Survey multiple arXiv papers and synthesize cross-paper themes with APA, IEEE, or BibTeX citations.
when_to_use: Multi-paper arXiv surveys, trend syntheses, or bibliographies; not single reviews.
license: Apache-2.0
---

# Systematic Literature Review

Conduct structured, breadth-first literature surveys across multiple arXiv papers, extract consistent per-paper evidence, synthesize cross-paper patterns, and format verified citations in APA, IEEE, or BibTeX.

**Skill boundary**: Use `academic-paper-review` for in-depth peer review of one paper, and `deep-research` for general non-academic web investigations.

## Execution Steps

### 1. Define Scope
Infer defaults and ask briefly only when ambiguity changes the output materially:
- Core research question and inclusion/exclusion criteria
- Target paper count, optional publication date window, optional arXiv category (`cs.CL`, `cs.LG`, `cs.CV`, etc.)
- Citation style: APA (default), IEEE, or BibTeX
- Output path: `slr-<topic-slug>-<YYYYMMDD>.md`

### 2. Retrieve Papers from arXiv (`web_fetch`)
Query the arXiv Atom HTTPS endpoint directly through `web_fetch` (which enforces HTTPS, SSRF checks, and response caps):
```text
https://export.arxiv.org/api/query?search_query=<URL_ENCODED_QUERY>&start=0&max_results=<N>&sortBy=<relevance|submittedDate|lastUpdatedDate>&sortOrder=descending
```
- Combine phrases with `+AND+` / `+OR+`; restrict domains with `+AND+cat:<category>` and time windows with `+AND+submittedDate:[YYYYMMDD0000+TO+YYYYMMDD2359]`.
- Keep each request bounded (`max_results` 10-30), paginate with `start=` only when needed, and deduplicate by bare arXiv ID (strip `http(s)://arxiv.org/abs/` and trailing version `vN`).
- Extract per `<entry>`: bare `arxiv_id`, normalized `title`, all `<author><name>` values, `<summary>` abstract, `published` and `updated` dates (`YYYY-MM-DD`), `<category term="..."/>`, `abs_url`, and `pdf_url`.
- Record every query string, sort mode, and date filter in the Methodology section. Report exact counts if fewer results exist, and stop with the real error if `web_fetch` fails — never invent entries.

### 3. Extract Structured Records
For each paper, capture:
- `arxiv_id`, `title`, `authors`, `published_date`
- One-sentence research question
- Methodological summary (1-2 sentences)
- Source-backed key findings (leave empty if the abstract reports no quantitative or concrete results)
- Source-backed limitations (1-2 sentences)

Distinguish abstract-only review from full-text reading and never infer unstated experiments.

### 4. Synthesize & Format Citations
Synthesize across the corpus rather than concatenating isolated summaries:
- **Themes**: recurring problem formulations or method families
- **Convergences**: findings confirmed across multiple papers
- **Disagreements**: conflicting results or conditional tradeoffs
- **Open Gaps**: shared unresolved weaknesses

If the retrieved corpus is too small or heterogeneous to cluster, state that directly instead of forcing weak groups. Read only the citation guide matching the requested style:
- `references/apa.md`
- `references/ieee.md`
- `references/bibtex.md`

### 5. Write & Summarize
Save the complete review to `slr-<topic-slug>-<YYYYMMDD>.md` via `write`, and return a brief chat summary containing key findings, theme bullets, exact paper count, saved path, and explicit disclosure that retrieval covered arXiv only.
