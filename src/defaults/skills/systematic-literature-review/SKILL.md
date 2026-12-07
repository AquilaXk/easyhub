---
name: systematic-literature-review
description: Survey multiple arXiv papers and synthesize themes in APA, IEEE, or BibTeX format.
when_to_use: Multi-paper literature surveys or annotated bibliographies; not single-paper reviews.
license: MIT
---

# Systematic Literature Review

Produce a structured systematic literature review (SLR) across multiple academic papers on a topic. Search arXiv via HTTPS API queries, extract structured per-paper evidence, synthesize cross-paper themes, and emit consistent citations in APA, IEEE, or BibTeX format.

**Boundary with `academic-paper-review`:** Use `academic-paper-review` for deep peer review of a single paper. Use this skill for breadth-first synthesis across multiple papers.

## When to Use

- Literature surveys or state-of-the-art reviews across multiple papers
- Cross-paper methodology comparisons or research trend overviews
- Annotated bibliographies in APA, IEEE, or BibTeX format

Do not use for single-paper critiques (`academic-paper-review`) or general non-academic web research (`deep-research`).

## Workflow

### Phase 1: Plan Scope

Infer parameters from the prompt and ask concise clarifying questions only when ambiguity would materially change the review:
- **Topic**: Core research question plus qualifiers (domain, methods, comparison targets)
- **Scope**: Initial target paper count, optional time window, optional arXiv category (e.g. `cs.CL`, `cs.CV`, `cs.LG`)
- **Citation format**: APA (default), IEEE, or BibTeX
- **Output path**: Workspace Markdown file path (default `slr-<topic-slug>-<YYYYMMDD>.md`)

### Phase 2: Query arXiv via HTTPS (`web_fetch`)

Query the official arXiv Atom API directly using EasyHub's built-in `web_fetch` tool (which enforces HTTPS, SSRF protection, and response byte bounds):

```text
https://export.arxiv.org/api/query?search_query=<URL_ENCODED_QUERY>&start=0&max_results=<N>&sortBy=<relevance|submittedDate|lastUpdatedDate>&sortOrder=descending
```

Query construction rules:
- Use `all:"<concept phrase>"` or combine terms with `+AND+` / `+OR+`; add `+AND+cat:<category>` (for example `cat:cs.CL`) when filtering by category.
- For date windows, append `+AND+submittedDate:[YYYYMMDD0000+TO+YYYYMMDD2359]` (URL-encode spaces/brackets cleanly).
- Keep `max_results` bounded (for example 10-30 per call) and paginate with `start=` only when broader coverage is requested.
- Extract from each `<entry>` in the returned Atom XML:
  - bare arXiv `id` (strip the `arxiv.org/abs/` URL prefix regardless of `http`/`https` scheme and version suffix `vN`, e.g. `1706.03762`)
  - `title` (normalized whitespace)
  - `authors` (all `<author><name>` entries)
  - `abstract` (`<summary>`)
  - `published` and `updated` dates (`YYYY-MM-DD`)
  - `categories` (`<category term="..."/>`)
  - `abs_url` (`https://arxiv.org/abs/<id>`) and `pdf_url` (`https://arxiv.org/pdf/<id>`)
- Deduplicate by bare arXiv `id` across complementary queries and record every query string, sort mode, and filter in the Methodology section.
- If arXiv returns fewer papers than requested, report the exact count without padding.
- If `web_fetch` fails (network error or non-200 status), report the exact error and stop — never fabricate paper metadata.

### Phase 3: Extract Structured Evidence

Extract small sets directly. For large sets, you may delegate bounded batches to subagents (passing only the fetched paper metadata and abstracts to avoid duplicate network calls) and validate every returned `arxiv_id` against the fetched set.

For each paper, record:
- `arxiv_id`, `title`, `authors`, `published_date`
- `research_question` (1 sentence)
- `methodology` (1-2 sentences)
- `key_findings` (source-supported bullet points; empty if abstract states no results)
- `limitations` (1-2 sentences grounded in the source)

Clearly distinguish abstract-only extraction from full-text inspection. Never infer experimental results that are not stated in the inspected source.

### Phase 4: Cross-Paper Synthesis and Citation Formatting

Synthesize across the corpus rather than listing papers sequentially:
- **Themes**: Recurring problem framings or methodological families supported by the corpus
- **Convergences**: Findings corroborated by multiple papers
- **Disagreements**: Conflicting results or methodological tradeoffs with explicit conditions
- **Gaps**: Unresolved limitations recurring across the set

If the set is too small or heterogeneous for thematic grouping, state that explicitly instead of forcing artificial themes.

Read **only** the reference template matching the requested citation style:
- `references/apa.md` — APA 7th edition (default)
- `references/ieee.md` — IEEE numeric citations in order of appearance
- `references/bibtex.md` — BibTeX entries (`@misc` for unverified preprints, venue entry types only when verified)

### Phase 5: Save and Summarize

Write the complete review to `slr-<topic-slug>-<YYYYMMDD>.md` in the workspace using `write`.
In your chat reply, provide:
1. A concise executive summary with key supported findings and material coverage limits
2. A bullet list of identified themes
3. The exact surveyed paper count and saved file path

## Notes

- **arXiv scope disclosure**: Because retrieval queries arXiv only, state this coverage boundary explicitly in the Methodology and Limitations sections rather than claiming exhaustive coverage of all venues.
- **No fabricated citations**: Every citation key, author list, year, and arXiv ID must match the fetched XML entries.
