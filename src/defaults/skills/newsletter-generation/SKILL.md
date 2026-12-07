---
name: newsletter-generation
description: Research recent news and write a scannable, curated newsletter issue.
when_to_use: Creating a weekly digest, industry roundup, or curated news briefing.
license: MIT
---

# Newsletter Generation

## Overview

Research, curate, and write a publication-ready newsletter combining verified news items with concise original synthesis. Output clean Markdown ready for email tools, web publishing, or HTML export.

## When to Use

- User asks for a newsletter, email digest, weekly roundup, monthly digest, or morning briefing
- User wants recent industry or technical developments curated into a scannable issue
- User wants a recurring newsletter format with consistent sections and tone

## Workflow

### Phase 1: Planning

#### Step 1.1: Confirm Parameters

| Parameter | Options | Default |
|-----------|---------|---------|
| **Topic(s)** | Primary subject area(s) | Required |
| **Format** | Daily digest, weekly roundup, deep-dive, industry briefing | Weekly roundup |
| **Audience** | Technical, executive, general, niche community | General |
| **Tone** | Professional, conversational, analytical | Conversational-professional |
| **Length** | Short (5 min), medium (10 min), long (15+ min) | Medium |
| **Frequency** | One-off or recurring issue | One-off |

#### Step 1.2: Select Structure

- **Daily Digest**: Top Story (1) -> Quick Hits (3-5) -> Stat/Quote of the Day -> What to Watch
- **Weekly Roundup**: Intro -> Top Stories (2-3) -> Trends & Analysis (1-2) -> Quick Bites (4-6) -> Tools & Resources (2-3) -> Closing
- **Deep-Dive**: Context -> Why It Matters -> Key Developments -> Expert Views -> Implications -> Further Reading
- **Industry Briefing**: Executive Summary -> Market Moves -> Company News -> Product/Tech -> Policy/Regulation -> Metrics -> Outlook

### Phase 2: Research and Curation

#### Step 2.1: Multi-Source Search

Use `web_search` with the actual current date from the session context. Never hardcode stale years.

```text
# Current developments
"[topic] news [current month] [current year]"
"[topic] announcement this week"

# Analysis and data
"[topic] industry report [current year]"
"[topic] metrics statistics latest"

# Practical tools and releases
"[topic] open source release [current year]"
```

#### Step 2.2: Curation Criteria

| Criterion | Guidance |
|-----------|----------|
| **Recency** | Prefer developments from the past 7-30 days |
| **Authority** | Favor primary announcements, papers, and established reporting |
| **Uniqueness** | Highlight fresh angles or underreported signal over recycled press releases |
| **Relevance** | Every item must directly serve the target reader |
| **Diversity** | Mix breaking news, data points, commentary, and actionable resources |

#### Step 2.3: Full-Article Extraction

Use `web_fetch` on primary stories to verify facts, numbers, dates, direct quotes, and implications before writing. Avoid summarizing paywalled articles the reader cannot verify.

### Phase 3: Writing

#### Section Guidelines

- **Top Stories**: Clear benefit-oriented headline, 1-2 sentence hook, 2-4 concise paragraphs of verified facts and context, one "Why it matters" takeaway, and an inline source link.
- **Quick Bites**: Bold headline + 2-3 sentence standalone takeaway + source link.
- **Trends & Analysis**: Observation -> Context -> Implication -> Actionable takeaway, backed by cited figures.

#### Tone Calibration

| Audience | Voice |
|----------|-------|
| **Technical** | Precise terminology, architectural tradeoffs, concrete numbers |
| **Executive** | Strategic impact, market dynamics, bottom-line implications |
| **General** | Accessible explanations, plain analogies, minimal jargon |

### Phase 4: Template and Quality Check

```markdown
# [Newsletter Name]

*[Tagline] — [Current Date]*

---

[One-sentence preview of the issue.]

## Top Stories

### [Headline 1]

[1-2 sentence hook.]

[2-4 concise paragraphs covering facts, context, and evidence.]

**Why it matters:** [Reader impact.]

[Source: Publication Name](URL)

## Trends & Analysis

### [Trend Title]

[Original synthesis backed by cited metrics.]

**Bottom line:** [One-sentence takeaway.]

## Quick Bites

- **[Headline]** — [2-3 sentence summary.] [Source](URL)
- **[Headline]** — [2-3 sentence summary.] [Source](URL)

## Tools & Resources

- **[Resource Name]** — [What it does and why it is useful.] [Link](URL)

## Closing Note

[Forward-looking thought or curated quote.]

---

*[Newsletter Name] curates [topic] news and analysis. All factual claims link directly to primary sources.*
```

#### Quality Checklist

- [ ] Every factual claim and metric links to a verified source URL
- [ ] Dates match the actual current date and requested window
- [ ] No duplicate stories across sections
- [ ] Consistent headings, link format, and tone throughout
- [ ] Summaries deliver value even without clicking every link
- [ ] User-supplied URLs or topics are incorporated

## Output

Return the finished Markdown issue directly or save it to a workspace file (such as `newsletter-<topic>-<date>.md`) using `write` when requested. Combine with `deep-research` when an issue requires deeper investigative sourcing.
