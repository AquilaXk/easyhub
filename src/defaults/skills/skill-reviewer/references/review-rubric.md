# Skill Review Rubric

Evaluate each dimension inside the requested audit scope on a clear qualitative scale (`strong`, `adequate`, `needs_work`, `blocking`) and tie every rating to concrete file/line evidence.

## Dimensions
1. **Trigger & Routing Precision**: `description` and `when_to_use` distinguish positive cases cleanly from sibling skills and avoid over-broad activation.
2. **Instruction Clarity**: Workflow stages are actionable, unambiguous, and ordered to avoid wasted tool calls or contradictory rules.
3. **Tool & Environment Fit**: Referenced tools, scripts, and paths match EasyHub's real runtime conventions.
4. **Resource & Budget Discipline**: Supporting files under `references/` or `assets/` are genuinely referenced, sized reasonably, and free of dead boilerplate.
5. **Safety & Boundaries**: Untrusted inputs are bounded, destructive/external actions require explicit intent, and `skillscan` findings are zero.
6. **Output Contract**: Expected deliverables, file paths, and failure disclosures are stated explicitly.
7. **Evidence & Eval Quality**: Claims about runtime effectiveness match retained test or evaluation artifacts.

## Finding Severity & Confidence
- **Severity**: `blocker`, `major`, `minor`, `nit`
- **Confidence**: `high` (directly verified in inspected files), `medium` (strong static inference), `low` (incomplete context or truncated input)
