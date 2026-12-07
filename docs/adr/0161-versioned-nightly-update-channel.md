# ADR 0161 — Versioned nightlies from main and an opt-in update channel

Date: 2026-12-04

Status: Implementation decision for the requested nightly channel. Supersedes
[ADR 0142](0142-nightly-prerelease-from-nightly-branch.md).

## Decision

Extend the stable release workflow instead of duplicating packaging. The
nightly lane checks the exact scheduled commit on `main` twice an hour, and
only builds if it descends from and differs from the most recently published
versioned nightly and at least six hours have elapsed. Manual nightly runs on
`main` use the same gate. The `PAUSE_NIGHTLY` Actions variable pauses only
scheduled runs.

Tag each build as `vX.Y.Z-nightly.YYYYMMDD.N`, using the next patch above the
checked-out package version and stable tags, the UTC date and the workflow run
number. Publish it as a non-latest GitHub prerelease after all four normal
platform jobs pass. Attach the same installer manifests and checksums as
stable, scoped to the nightly release. Keep existing stable triggers and
version selection. Retire the rolling workflow; leave its branch and release
as historical records, ignored by both new channels. Do not delete old tags
or releases automatically.

Stable is the default, including for manually downloaded nightly builds.
An explicit desktop preference in **Settings → About and storage** opts an
installation into updates from versioned prereleases in the canonical
repository only. Install still requires user action and all existing
artifact checks, mail draining and native close safeguards. The macOS
installer retains the same verified, ad-hoc-signed DMG route. Returning to
stable does not downgrade; a strictly newer stable version must be available.
The browser host and website downloads remain on stable.

## Consequences

Both channels use one app identity and data profile. Back up before trying
nightly; a newer schema may not open in older builds. No new secrets are
required. GitHub Actions must be enabled and its publish job must be allowed
to create versioned tags and publish releases. A hosted run and native
two-version updates require separate verification.
