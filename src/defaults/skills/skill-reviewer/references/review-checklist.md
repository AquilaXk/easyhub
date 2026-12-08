# Skill Review Checklist

## 1. Deterministic Gates
- [ ] `validate-skill.mjs` exits cleanly with zero errors and zero warnings
- [ ] `skillscan` emits zero blocking (`CRITICAL`) findings and zero unexpected warnings
- [ ] Frontmatter `name` matches directory name and `description` fits EasyHub's byte budget

## 2. Routing & Triggering
- [ ] Positive use cases are concrete and domain-specific
- [ ] Boundary against neighboring skills is explicitly stated when overlap exists
- [ ] No generic filler phrases that cause false-positive triggering

## 3. Instructions & Output Contract
- [ ] Steps are concrete and executable with EasyHub's built-in tools
- [ ] Failure modes, missing data, and access gates fail closed instead of fabricating results
- [ ] Output format, file naming, and language matching rules are clear

## 4. Resources & Safety
- [ ] Every referenced file under `references/` or `assets/` exists and is non-empty
- [ ] No unused scripts, embedded credentials, external binary downloads, or unsafe shell patterns
- [ ] Untrusted content handling rules are present when reading external inputs

## 5. Evidence & Assurance
- [ ] Stated assurance level matches retained artifacts (never exceeds `static_only` without executed evals)
