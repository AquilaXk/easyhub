---
name: newsletter-generation
description: Research timely developments and compose a scannable, well-sourced newsletter issue.
when_to_use: Writing a weekly digest, curated industry roundup, or recurring news briefing.
license: Apache-2.0
---

# Newsletter Generation

Research, filter, and draft publication-ready Markdown newsletters that pair verified reporting with crisp editorial takeaways.

## 1. Issue Brief

Determine or infer the issue parameters before searching:
- **Domain / topic**: primary focus area and any user-supplied links
- **Cadence & format**: daily brief, weekly roundup (default), topic deep-dive, or executive briefing
- **Audience & voice**: technical (tradeoffs and metrics), executive (strategic impact), or general (clear, jargon-light)
- **Reading length**: short (~5 min), medium (~10 min, default), or extended (~15 min)

## 2. Gathering & Curation

1. Run targeted `web_search` queries anchored to the session's actual current date (never hardcode stale years). Combine release announcements, quantitative reports, and notable open-source or product launches.
2. Fetch primary sources with `web_fetch` for every lead item so dates, quotes, and statistics are verified directly rather than copied from search snippets. Skip unverifiable paywalled summaries unless the user supplies the text.
3. Filter candidates by five tests: recency (typically 7-30 days unless writing a retrospective), primary-source authority, concrete signal over PR fluff, relevance to the target audience, and variety across news, data, and tools.

## 3. Issue Blueprint

Adapt the layout to the selected format (weekly roundup baseline):
1. **Masthead**: title, one-line positioning tagline, and issue date
2. **Opening hook**: 2-3 sentences framing the single most important theme
3. **Lead Stories (2-3)**: informative headline, short context hook, 2-3 tight paragraphs of verified facts, a bold **Why it matters** takeaway, and a direct source link
4. **Signal & Analysis (1-2)**: cross-story synthesis linking observed data to practical consequences, ending with a one-sentence **Bottom line**
5. **Quick Hits (4-6)**: bold headline + 2-sentence self-contained summary + source link
6. **Tools & Reads (2-3)**: useful releases, papers, or guides with a one-line reason to care
7. **Closing note**: brief forward-looking wrap-up

## 4. Editorial Quality Check

- Every metric, quote, and factual claim includes an inline Markdown link to a verified source
- No story is duplicated across sections
- Summaries remain valuable on their own without forcing clicks
- Headings, punctuation, and voice stay consistent from top to bottom

Return the Markdown issue in chat, or save it with `write` (e.g., `newsletter-<slug>-<YYYYMMDD>.md`) when requested. Pair with `deep-research` when lead stories require deep multi-source investigation.
