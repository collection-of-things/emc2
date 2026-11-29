# ADR 0142 — Nightly prerelease built from the `nightly` branch

Date 2026-11-29

Status Proposed, pending maintainer review.

## Context

Every eligible push to `main` already publishes a stable patch release
(ADR 0064), so unreviewed or experimental work has no installable build. A
maintainer asked for a Nightly build. Hosted minutes are capped and macOS
runners bill at ten times the Linux rate.

## Decision

- `.github/workflows/nightly.yml` runs once a day and on manual dispatch. Its
  first job compares the `nightly` branch head with the `nightly` tag and stops
  when the branch is missing or unchanged, so idle days cost one short Linux
  job.
- A moved branch is tested on Linux and packaged for Linux x64, Windows x64
  and macOS arm64. macOS x64 is left out to limit 10x minutes.
- Builds keep the existing `<version>-ci.<run>.<attempt>` stamp from
  `scripts/set-build-version.mjs`. No version script changes.
- Publishing replaces one rolling prerelease and tag named `nightly` with the
  three installers and `SHA256SUMS.txt`. It is never marked latest and carries
  no updater manifests.
- `desktop/updates.ts`, `scripts/web-deploy.mjs` and `release.yml` are
  unchanged. They accept only stable, non-prerelease `vX.Y.Z` releases, so
  stable installs and the web host never move to a nightly.
- Nightly keeps the stable app identity and data folder. It installs over the
  stable app and does not update itself.

## Consequences

Someone must push to `nightly` for a build to appear. A nightly that changes
the profile format may leave data a stable build cannot open; the release
notes tell testers to back up first. A separate app identity, data folder and
self-updating nightly channel need their own decision. The workflow has not
run on GitHub; its first run is unverified.

## Verification

`scripts/auto-release-workflow.test.mjs` checks the triggers, the unchanged
branch gate, runner list, action pins and prerelease publication. `actionlint`
passes locally.
