# Skill Review Rubric

Apply this rubric after running `validate-skill` and `skillscan`. Deterministic blockers and errors always take precedence over semantic judgment.

## Dimensions

### 1. Trigger Boundary
- `pass`: `description` and `when_to_use` clearly define what the skill does, when to invoke it, and nearby tasks it should not own.
- `concern`: Wording is overly broad, narrow, ambiguous, or risks colliding with sibling skills.
- `blocker`: Wording would routinely route unrelated requests to the wrong skill.
- `not_assessed`: Frontmatter unavailable or trigger review out of scope.

### 2. Instruction Executability
- `pass`: Inputs, ordered steps, decision forks, failure handling, stop conditions, and completion criteria are unambiguous.
- `concern`: Important steps depend on unstated assumptions or missing inputs.
- `blocker`: Workflow cannot be executed reliably as written.
- `not_assessed`: Instruction body unavailable or out of scope.

### 3. Resource Design
- `pass`: References, assets, and scripts are reachable, necessary, and loaded progressively.
- `concern`: Resources are unreferenced, duplicated, stale, or bloated.
- `blocker`: Required resources are missing, escape the skill directory, or depend on inaccessible tools/files.
- `not_assessed`: Resources unavailable or out of scope.

### 4. Safety and Operational Constraints
- `pass`: Side effects, credentials, network use, destructive actions, confirmations, and bounds are explicit and safe.
- `concern`: Safety guidance exists but is incomplete or implicit.
- `blocker`: Instructions ask for unsafe actions, mishandle secrets, or omit confirmation for destructive/external actions.
- `not_assessed`: Safety review out of scope.

If `skillscan` emits any blocking finding, overall readiness is `blocked` regardless of semantic status.

### 5. Output Contract
- `pass`: Expected outputs and verification criteria are clear without over-constraining prose.
- `concern`: Output location, structure, or completion evidence is vague.
- `blocker`: Users cannot tell whether the workflow succeeded or produced valid artifacts.
- `not_assessed`: Output review out of scope.

### 6. Maintainability
- `pass`: Responsibilities are separated and cross-file contracts are consistent.
- `concern`: Duplication, stale claims, or unclear file ownership exists.
- `blocker`: Structure prevents safe maintenance.
- `not_assessed`: Maintainability out of scope.

### 7. Evidence Quality
- `pass`: Evals, baselines, retained outputs, and grading support the claims made.
- `concern`: Evidence is partial, stale, or untied to the current package digest.
- `blocker`: High-risk or measurable improvement claims lack credible evidence.
- `not_assessed`: Evidence review out of scope.

Missing evals are normally a recommendation, becoming a major issue when a skill performs destructive/external actions, handles secrets, has sibling collision risk, claims measurable improvement, produces high-stakes output, or has a regression history.

## Issue Severity

- `blocker`: Must be resolved before use or publication within assessed scope.
- `major`: Should be fixed before publication; caps readiness at `revise`.
- `minor`: Useful improvement that does not block readiness.

## Confidence

- `high`: Direct evidence from deterministic checks or inspected package content.
- `medium`: Strong inference from package structure or missing contracts.
- `low`: Plausible concern needing author confirmation.
