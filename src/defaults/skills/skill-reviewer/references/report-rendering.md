# Skill Review Report Format

Keep machine enums (`blocked`, `revise`, `publish_candidate`, `static_only`, `trigger_checked`, `behavior_verified`, `regression_verified`, `not_assessed`) untranslated in structured fields. Write prose explanations in the user's language.

## Canonical Sections (Full Audit)
1. **Executive Summary** — 2-3 sentence verdict and top takeaway
2. **Readiness** — enum + one-line justification
3. **Assurance** — enum + evidence basis
4. **Scope and Completeness** — inspected files, skipped checks, and limitations
5. **Findings** — list ordered by severity (`blocker` -> `nit`), each with:
   - `severity`, `confidence`, `location` (`file:line`), `evidence`, `impact`, `remediation`
6. **Dimension Review** — 7-dimension summary table
7. **Trigger Analysis** — positive fit and sibling collision assessment
8. **Resource and Script Review** — layout, references, and `skillscan` results
9. **Evidence** — retained validator/eval artifacts reviewed
10. **Suggested Rewrites** — paste-ready diffs/snippets (read-only; never edit files)
11. **Recommended Actions** — prioritized next steps

For focused audits, keep sections 2, 3, 4, 5, 9, and 11 and omit unrelated sections.
