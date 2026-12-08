# Assurance Ladder & Evidence Verification

Keep **Assurance** (what has been empirically proven) strictly separate from **Readiness** (whether defects were found in static review).

| Level | Required Retained Evidence |
|-------|----------------------------|
| `static_only` | `validate-skill` + `skillscan` output and static file inspection only |
| `trigger_checked` | Positive and negative trigger-routing cases executed with retained pass/fail artifacts |
| `behavior_verified` | Objective output/workflow assertions executed against the current package digest with retained outputs |
| `regression_verified` | Side-by-side comparison against a frozen baseline with retained grading records |

Rules:
- If the skill changed after an eval run (digest mismatch), downgrade assurance to the highest level proven for the current version.
- Never infer runtime quality from clean prose alone; mark unverified runtime claims explicitly.
