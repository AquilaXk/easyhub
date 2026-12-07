# Eval Design for Skills

Use evals to prove routing and behavior claims. Static review can recommend evals, but it must never claim runtime verification without retained runs.

## Trigger Evals

A trigger eval set should include:

- positive cases that should invoke the skill;
- negative cases that should route elsewhere;
- sibling collision cases when another skill owns an adjacent boundary;
- short rationales for each case.

Example trigger-eval list shape:

```json
[
  {
    "query": "Review this skill for publication readiness",
    "should_trigger": true,
    "rationale": "Explicit skill review request"
  }
]
```

## Behavior Evals

Behavior evals should retain:

- reviewed package digest;
- model and runtime identity;
- prompt and expected behavior;
- tool trace;
- output artifact;
- assertion or grading result.

## Baseline Comparisons

To claim improvement, retain both the frozen baseline and candidate package digests. Use `regression_verified` only when comparison artifacts and grading evidence are present.
