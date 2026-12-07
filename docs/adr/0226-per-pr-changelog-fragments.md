# ADR 0226: Keep changelog entries in per-PR fragments

Date: 2026-12-07
Status: Accepted

## Context

Parallel PRs add entries to the same Unreleased headings in CHANGELOG.md.
When one stack merges, other stacks can conflict even when their code does
not overlap. Publication should still use curated release notes rather
than PR titles ([ADR 0106](0106-changelog-release-notes.md)).

## Decision

Each PR with user-visible changes adds one uniquely named Markdown file in
[`changes/`](../../changes/README.md). The filename supplies the category and the
body supplies the entry. Release preparation runs
`node scripts/release-notes.mjs --collect X.Y.Z` to write the dated version
section and consume fragments together with any legacy Unreleased entries.
Fragments sort by filename within each category, after existing entries.

Publication still prefers the versioned section. If it lacks notes, the
existing release-notes command can render fragments with any legacy
Unreleased entries. Push releases and the local release command also
retain the legacy Unreleased-only fallback. Missing notes still block
publication. The fallback does not modify the source checkout.

## Consequences

Independent PRs no longer need to touch the same changelog lines. Only release
preparation changes the versioned history. If a fallback publishes uncollected
notes, the release owner must archive and remove those entries before the next
release. Open PRs using the old format can adopt fragments as their owners
rebase them; this decision does not restack them automatically.
