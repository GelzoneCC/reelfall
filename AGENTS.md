# Project Agent Instructions

## Project knowledge

AI project knowledge lives under `.ai/`. It is private: git ignores the folder, and it must never be committed or pushed.

At the start of meaningful work:

1. Read `.ai/MEMORY.md`.
2. Read `.ai/CONSTRAINTS.md`.
3. Read `.ai/PROGRESS.md`.
4. Use `.ai/INDEX.md` to locate relevant specs and decisions.
5. Read only the relevant files under `.ai/specs/` and `.ai/decisions/`.
6. Inspect `.ai/runs/INDEX.md` or individual run files only when historical context is needed.

Do not load the entire `.ai/runs/` history by default.

## Knowledge responsibilities

- `.ai/MEMORY.md`: minimal context future sessions need immediately.
- `.ai/CONSTRAINTS.md`: a short list of explicit user-stated or externally imposed limits.
- `.ai/PROGRESS.md`: current status, completed work, remaining work, and next steps.
- `.ai/specs/`: current expected behavior; specs are the current truth, not history.
- `.ai/decisions/`: durable design decisions and their rationale.
- `.ai/runs/`: concise historical records of meaningful work.
- `.ai/INDEX.md`: navigation only; do not duplicate source content here.
- `.ai/runs/INDEX.md`: run-history search entry point, not a second run log.

## When to create a run

A run is one meaningful unit of work with a clear goal and result. A run may include changes to many files, debugging, and validation, but do not create separate runs for every command, retry, or small edit.

Create a run when work materially changes code, behavior, project state, a spec, or a durable decision. Do not create one for trivial inspection or conversation-only work.

Run filenames must use:

`.ai/runs/RUN-YYYYMMDD-NNN-domain-action.md`

- `NNN` is a zero-padded sequence starting at `001` for each date.
- `domain` must match a stable project domain or spec name.
- `action` must describe the outcome, not use vague words such as `fix`, `final`, or `update` alone.
- The frontmatter `id` contains only `RUN-YYYYMMDD-NNN`.
- Store every run directly under `.ai/runs/`; do not create year, month, or date subdirectories.

## Templates are contracts

When creating files under `.ai/`, follow:

- `.ai/templates/run.md`
- `.ai/templates/decision.md`
- `.ai/templates/spec.md`

The template defines the required structure. Files under `.ai/examples/` define the expected level of detail and writing style.

- Preserve YAML field names and section heading order.
- Use only the status values documented in the corresponding template.
- Use YAML lists for all relationship fields, including empty relationships.
- Reference documents by stable ID in frontmatter and link them in the body when useful.
- Omit an optional body section only when the template explicitly allows it and it adds no useful information.
- Never leave template placeholders in a committed document.

## Traceability

Every durable change must be traceable from a run to the truth it changed:

- A run lists affected spec IDs in `related_specs`.
- A run lists relevant decision IDs in `related_decisions`.
- A new decision identifies its originating run in `introduced_by`.
- A changed spec adds the run ID to `updated_by` and applicable decision IDs to `related_decisions`.
- `.ai/PROGRESS.md` records its latest run in `updated_by` and in the affected domain section.

Use `depends_on` only for runs whose result was a prerequisite. Use `supersedes` only when a newer record intentionally replaces an older one; update the older record's status to `superseded` where applicable.

## After meaningful work

1. Create or finish the run record from `.ai/templates/run.md`.
2. Add any new durable user-stated limit to `.ai/CONSTRAINTS.md`.
3. Update affected specs when expected behavior changed.
4. Create or update decision records for durable choices.
5. Update `.ai/PROGRESS.md` with current state and remaining work.
6. Update `.ai/MEMORY.md` only if future sessions need the information immediately.
7. Update `.ai/INDEX.md` when navigation targets or current focus changed.
8. Update `.ai/runs/INDEX.md`: keep `Recent Runs` newest-first and `Timeline` oldest-first.

## Constraint rules

Use `.ai/CONSTRAINTS.md` only for limits the user explicitly stated or that come from a hard external requirement. Do not infer new constraints from preferences, implementation choices, temporary blockers, or ordinary requirements.

- Keep each constraint to one concise bullet using: `- [Added: YYYY-MM-DD] [Source: <source>] <constraint>`.
- Use `Source: User` for a directly stated user constraint. For an external source, use a stable file path, URL, policy name, or decision ID.
- Preserve the user's intended meaning; rewrite only for clarity.
- Group by domain only when useful.
- Remove or mark a constraint superseded when the user changes it.
- Do not create IDs, individual constraint files, or duplicate a constraint in specs or decisions.

## Concise memory principle

Store conclusions, current state, constraints, decisions, validation results, and concrete next steps. Do not store raw reasoning, conversation transcripts, repeated failures, command logs, tool output, secrets, credentials, tokens, or personal data.
