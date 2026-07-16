# Modifying-agent organization protocol

Linked from the root [AGENTS.md](../../AGENTS.md) "Mandatory modifying-agent organization standard"
section. This holds the full activation triggers, the read-lease validity/invalidation rules, and
the repository interpretation/priority note. The root keeps the condensed rule (read the standard
completely before any modifying work, state the read + narrowest owner), the 5-item priority
order, and the "In short:" summary.

`docs/architecture/codebase-organization.md` is the canonical standard for code ownership,
placement, dependencies, naming, file design, comments, and test placement. These root
instructions apply throughout the repository. Nested `AGENTS.md` files add layer-specific rules;
they do not replace this requirement.

## Modifying-agent activation

An agent becomes a modifying agent when it intends to:

- Produce a concrete implementation or refactoring plan expected to result in repository changes.
- Create, edit, move, rename, or delete code, tests, configuration, scripts, build files, CI files,
  or architecture documentation.
- Delegate planning or implementation that may result in those changes.
- Transition from read-only investigation into planning or implementing a fix.

Before producing the implementation plan, and before making any modification, the agent must:

1. Read `docs/architecture/codebase-organization.md` completely, from its first line through EOF.
2. Read the applicable behavioral specifications and nested `AGENTS.md` files.
3. Identify the narrowest feature, capability, resource, provider, or boundary that owns the
   planned change.
4. State that the complete organization standard was read and name the chosen owner before
   presenting the plan or editing files.

Do not rely on memory, a previous task, excerpts, a context summary, another agent's summary, or
another agent's acknowledgment. The completed read remains valid across ordinary conversation
turns, implementation iterations, test failures, review corrections, and small plan adjustments
within the same modifying task.

If a read-only task becomes a modifying task, stop and complete the required reading before
proposing the implementation plan. Pure read-only analysis, status reporting, and hypothetical
discussion do not activate this requirement. Every newly spawned or handed-off agent that may
plan modifications or edit files must complete its own full read before planning or editing.

## Read-lease invalidation

The modifying agent must read the complete organization document again before its next planning
or editing action when either of these occurs:

- The conversation or agent context is compacted, summarized, or replaced.
- The original implementation plan is abandoned at an architectural or organizational level.

Foundational replanning includes:

- Starting the implementation over or from scratch.
- Rethinking the approach or taking a fundamentally different approach.
- Discarding the current ownership model, module boundaries, source-tree layout, or dependency
  direction.
- Discovering that the plan rests on incorrect architectural assumptions and replacing those
  foundations rather than correcting the existing plan locally.

It does not include:

- Adding, removing, reordering, or clarifying implementation steps.
- Changing specific files while preserving the same ownership model.
- Fixing tests, compiler errors, regressions, or review findings within the existing approach.
- Extracting another helper or component consistent with the plan.
- Expanding into another layer while retaining the original approach.
- Rebasing, refreshing from `main`, resolving merge conflicts, or recreating a branch without
  changing the implementation approach.
- Pausing and resuming while the original context remains intact.

Decision rule: if the original ownership boundaries, module layout, and dependency direction still
govern the work, the plan is being refined and the read remains valid. If those foundations are
being discarded, the plan is being replaced and the document must be read again.

When work expands into another directory or architectural layer, read its nested `AGENTS.md` and
relevant specifications before planning changes there. The complete organization document does not
need to be reread while the existing read remains valid.

## Repository interpretation and priority

Where the organization standard refers to `spec/`, this repository's equivalent is `docs/spec/`.
Its framework-specific trees and examples are conceptual; apply their ownership and dependency
rules through this repository's Svelte, Rust, Swift, Kotlin, and Tauri structures.

Apply organization guidance in this order:

1. System and explicit user instructions.
2. CRITICAL safety, data-integrity, compatibility, and behavioral rules in `AGENTS.md`.
3. Applicable requirements in `docs/spec/` and the nearest nested `AGENTS.md`.
4. `docs/architecture/codebase-organization.md`.
5. Existing implementation patterns.

If the organization standard conflicts with a higher-priority requirement, preserve the
higher-priority requirement and report the conflict.
