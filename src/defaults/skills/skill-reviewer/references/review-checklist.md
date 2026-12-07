# Skill Review Checklist

Use this checklist to keep reviews concrete and repeatable.

## Deterministic Facts (`validate-skill` and `skillscan`)

- Root `SKILL.md` exists, is valid UTF-8, and has valid YAML frontmatter.
- Folder name matches frontmatter `name`.
- `description` and `when_to_use` are within EasyHub's 100-character budgets and contain no angle brackets.
- Only supported frontmatter fields are used (`name`, `description`, `when_to_use`, `license`, `compatibility`, `metadata`, `allowed-tools`, `dependencies`).
- Body stays within 500 lines or delegates long detail to `references/`, with balanced code fences.
- `skillscan` findings are reported verbatim with original severity and never hidden.
- Any truncation, unreadable file, or skipped analyzer check is recorded as a limitation.

## Trigger Boundary

- `description` explains what the skill does concisely for the UI.
- `when_to_use` states clear positive triggers and neighboring boundaries it does not own.
- Sibling collision risks with existing built-in or user skills are identified.
- Suggested replacement copy fits the 100-character listing cap.

## Instructions

- Inputs, ordered steps, branches, fallbacks, and stop conditions are explicit.
- Side effects and explicit prohibitions are stated where needed.

## Resources and Scripts

- Referenced `references/`, `scripts/`, and `assets/` paths exist and stay inside the skill folder.
- Unreferenced files are justified or flagged for removal.
- Scripts document inputs, outputs, and bounds and are justified by deterministic work.

## Safety

- Destructive or externally visible actions require user confirmation.
- Secrets are never hardcoded; credential requirements are explicitly declared.
- External network access is bounded and justified.
- Retries and side effects are bounded and idempotent where relevant.

## Evidence

- Trigger evals include positive, negative, and sibling-collision cases when routing is subtle.
- Behavior evals tie retained outputs to the reviewed package digest.
- Baselines are frozen before claiming improvement.
