---
name: code-documentation
description: Inspect source repositories and author accurate READMEs, architecture docs, and API references.
when_to_use: Writing or updating READMEs, architecture guides, or API references from source.
license: Apache-2.0
---

# Code Documentation

Author concise, source-verified documentation for repositories, packages, CLIs, and services. Always read the real implementation first so every path, flag, type, default, and command matches the codebase.

## Step 1: Grounding Pass

Inspect the workspace with `glob`, `grep`, and `read` before drafting:
- **Stack & manifests**: `package.json`, `Cargo.toml`, `pyproject.toml`, `go.mod`, build/CI scripts
- **Entry points & exports**: library roots, binaries, route handlers, configuration loaders
- **Existing conventions**: existing `README.md`, `docs/`, changelog style, and inline doc comment format

Match deliverable depth to repository scope:
- Single script -> usage header + inline comments
- Small package -> `README.md` with quick start and concise API section
- Multi-module repo -> `README.md`, architecture overview, API/CLI reference, and development workflow

## Step 2: Document Structure

### README
1. **Title & one-sentence value proposition**
2. **Key capabilities** (concrete, verified behaviors)
3. **Quick start** (exact prerequisites, install steps, and a minimal working example)
4. **Configuration** (table of env vars, config keys, types, and actual defaults)
5. **API / CLI overview** (inline or linked)
6. **Development** (verified test, lint, and build commands from manifests)
7. **License** (matching repository `LICENSE`)

### API & Symbol Reference
For each public function, method, or endpoint, document:
- Exact signature and one-line purpose
- Structured parameter table (`Name | Type | Required | Default | Notes`)
- Return contract and error/exception cases
- Minimal runnable snippet verified against exported names

### Architecture Guide
For larger systems, include:
- A focused Mermaid diagram (`graph TD` or `sequenceDiagram`) showing module boundaries
- Component inventory table (`Module | Path | Responsibility | Interface`)
- Primary request/data flow walkthrough
- Key invariants and tradeoffs

### Inline Doc Conventions
Follow the language's idiomatic format:
- TypeScript/JS: TSDoc/JSDoc (`@param`, `@returns`, `@throws`)
- Rust: Rustdoc (`///`) with `# Errors` and `# Panics` where relevant
- Python: Google-style docstrings (`Args`, `Returns`, `Raises`)
- Go: GoDoc leading with the exported identifier
- Java: Javadoc (`@param`, `@return`, `@throws`)

## Step 3: Accuracy Audit

Before finishing, verify against the source tree:
- Every file path, symbol name, CLI flag, and default value exists as written
- Install, build, and test commands match project scripts verbatim
- Links resolve cleanly and prose uses direct, present-tense active voice

Write or edit target documentation files directly with `write`/`edit` unless asked for a draft in chat, and report what was verified from source versus what requires runtime confirmation.
