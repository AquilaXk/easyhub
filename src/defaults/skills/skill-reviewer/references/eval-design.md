# Skill Evaluation Design Standards

When evaluating or proposing runtime checks for a skill, separate three complementary test layers:

## 1. Trigger Routing Suite
- Include realistic positive prompts (phrased naturally, without mentioning the skill name) and near-miss negative prompts that belong to sibling skills or general chat.
- Record precision and false-positive collision notes.

## 2. Behavior Assertions
- Define observable, objective checks on produced outputs (required sections, tool invocation discipline, fail-closed handling on missing data, valid schemas/citations).
- Avoid brittle substring checks on stylistic prose where semantic structure is what matters.

## 3. Baseline Regression Comparison
- Freeze a baseline snapshot of the skill or pre-skill behavior and run identical prompts against both candidate and baseline.
- Retain inputs, outputs, and grading notes tied to the reviewed package digest so regressions are auditable.
