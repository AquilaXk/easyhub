# Effect Verification

Readiness and assurance are separate.

## Assurance Levels

- `static_only`: The package was inspected statically with `validate-skill`, `skillscan`, and rubric review. No runtime evidence was retained.
- `trigger_checked`: Positive and negative routing cases were executed against a stated model/runtime and retained.
- `behavior_verified`: Behavior assertions passed for the reviewed package digest.
- `regression_verified`: A frozen baseline and reviewed package were compared with retained outputs and grading evidence.

## Evidence That Raises Assurance

To move beyond `static_only`, retained evidence must include:

- subject package digest;
- model ID;
- EasyHub runtime version;
- prompt inputs;
- tool trace;
- outputs;
- assertions or grading result;
- timestamp.

If any item is missing, stale, contradictory, or attached to a different package digest, document the limitation and keep the lower assurance level.

## Risk-Based Evidence

Missing evals become a material concern when a skill:

- performs destructive or externally visible actions;
- handles secrets or sensitive data;
- carries sibling-routing collision risk;
- claims measurable improvement over a baseline;
- produces high-stakes output;
- has a history of regressions.
