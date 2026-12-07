# Report Rendering

The canonical review contract is `review-report.v1`. Markdown output is a human-readable view of that contract.

## Full Review Sections

1. Executive Summary
2. Readiness
3. Assurance
4. Scope and Completeness
5. Findings
6. Dimension Review
7. Trigger Analysis
8. Resource and Script Review
9. Evidence
10. Suggested Rewrites
11. Recommended Actions

Focused reviews may omit unrelated analytical sections, but must retain scope, readiness, assurance, evidence, and recommended actions.

## Machine Enums

Keep enum values untranslated in structured fields:

- Readiness: `blocked`, `revise`, `publish_candidate`
- Assurance: `static_only`, `trigger_checked`, `behavior_verified`, `regression_verified`
- Dimension status: `pass`, `concern`, `blocker`, `not_assessed`

Localized explanatory labels may appear beside enum tokens in prose.

## Finding Format

Each finding should include:

- severity: `blocker`, `major`, or `minor`;
- confidence: `high`, `medium`, or `low`;
- location: path and line when available;
- observed evidence;
- user impact;
- remediation;
- suggested replacement when there is a small paste-ready fix.

Avoid large verbatim quotes. Never quote suspected secrets.
