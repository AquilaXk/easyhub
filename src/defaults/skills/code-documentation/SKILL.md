---
name: code-documentation
description: Analyze codebases and write READMEs, architecture guides, and API documentation.
when_to_use: Writing or refreshing READMEs, architecture docs, or API references from source code.
license: MIT
---

# Code Documentation

## Overview

Generate accurate, well-structured documentation for repositories, libraries, services, and APIs. Always inspect the real codebase first so signatures, defaults, paths, and examples match the actual implementation.

## Core Capabilities

- Write or update `README.md` with setup, quick start, configuration, and usage examples
- Document public APIs (functions, classes, CLI flags, HTTP/RPC endpoints) from source
- Produce architecture overviews, component maps, and data-flow diagrams
- Write inline documentation in ecosystem-native style (TSDoc/JSDoc, Google docstrings, GoDoc, Rustdoc, Javadoc)
- Create onboarding guides, migration notes, and Keep a Changelog entries

## Documentation Workflow

### Phase 1: Codebase Analysis

Inspect the workspace before writing a single line of prose.

#### Step 1.1: Project Discovery

Use `glob`, `read`, and `grep` to verify:

| Field | Where to Look |
|-------|---------------|
| **Language(s)** | File extensions, `package.json`, `Cargo.toml`, `pyproject.toml`, `go.mod` |
| **Framework & Dependencies** | Manifests and lockfiles |
| **Build & Test Commands** | `scripts`, `Makefile`, `justfile`, CI workflows |
| **Directory Layout** | Top-level folders and module boundaries |
| **Public Entry Points** | `exports`, `bin`, `lib.rs`, `__init__.py`, CLI routers |
| **Existing Docs** | Existing `README.md`, `docs/`, inline comments, ADRs |

#### Step 1.2: Extract Public API Surface

Search for exported symbols, config schemas, environment variables, and error types with `grep` and `read` so every documented parameter, type, default value, and error matches the code.

#### Step 1.3: Match Scope to Project Size

| Project Size | Recommended Deliverables |
|--------------|--------------------------|
| **Single file / script** | Usage header + inline comments |
| **Small library** | `README.md` with quick start and inline API reference |
| **Medium project** | `README.md` + API docs + runnable examples |
| **Large project** | `README.md` + Architecture + API reference + Contributing + Changelog |

### Phase 2: Authoring Templates

#### Step 2.1: README Structure

```markdown
# Project Name

[One-line summary: what it does and why it exists]

## Features
- [Concrete capability 1]
- [Concrete capability 2]

## Quick Start

### Prerequisites
- [Runtime and exact version constraint]

### Installation
[Copy-paste-ready install commands]

### Basic Usage
[Minimal working example verified against real exports]

## Configuration
[Table of environment variables, config files, and defaults]

## API Reference
[Inline reference or link to dedicated API docs]

## Development
- Setup, test, lint, and build commands verified from project scripts

## License
[Actual project license]
```

#### Step 2.2: Function and Class API Reference

Document every public function or method with:
- Exact signature and brief summary
- Parameter table (`Parameter | Type | Required | Default | Description`)
- Return type and semantics
- Error / exception conditions
- Minimal working example

For classes or structs, include constructor/factory usage, configuration fields, methods, and read-only versus mutable properties.

#### Step 2.3: Architecture Overview

Include for medium-to-large systems:
- High-level Mermaid diagram (`graph TD` or `sequenceDiagram`)
- Component table (purpose, file path, dependencies, public interface)
- End-to-end data flow for primary operations
- Key design decisions (context, decision, rationale, tradeoffs)

#### Step 2.4: Language-Specific Inline Conventions

| Language | Format | Reference Style |
|----------|--------|-----------------|
| **Python** | Google-style docstrings (`Args`, `Returns`, `Raises`) | PEP 257 |
| **TypeScript / JS** | TSDoc / JSDoc (`@param`, `@returns`, `@throws`) | TypeDoc |
| **Go** | GoDoc comments starting with symbol name | Effective Go |
| **Rust** | Rustdoc (`///`) with `# Errors`, `# Panics`, `# Examples` | Rust API Guidelines |
| **Java** | Javadoc (`@param`, `@return`, `@throws`) | Oracle Javadoc Guide |

### Phase 3: Verification

Before finalizing, check every item against the source tree:

- [ ] Every documented file path exists in the repository
- [ ] Every symbol name, parameter, type, and default matches actual code
- [ ] Install, build, and test commands match project manifests
- [ ] Configuration variables and defaults are verified from code
- [ ] Internal and external links are valid
- [ ] Existing documentation conventions and language are respected

## Style Principles

1. **Lead with purpose**: Explain what problem the code solves before diving into mechanics.
2. **Progressive disclosure**: Quick start first, advanced configuration and internals later.
3. **Show working examples**: Prefer concise, accurate examples over long prose.
4. **Active voice and present tense**: "The server listens on port 8080" rather than passive or future phrasing.
5. **Use tables for structured specs**: Parameters, flags, env vars, and error codes belong in tables.

## Output

Write or update documentation files directly in the target workspace paths (such as `README.md` or `docs/...`) using `write` or `edit`, preserving existing repository structure unless the user requests a standalone copy. Summarize what was verified from source and note any areas that still need runtime validation.
