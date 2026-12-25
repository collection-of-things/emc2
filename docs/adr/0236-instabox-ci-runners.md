# ADR 0236: Run Linux and macOS jobs on Instabox

Date: 2026-12-25
Status: Proposed
Amends: [ADR 0065](0065-github-hosted-runners.md),
[ADR 0105](0105-automatic-public-pr-ci.md) and
[ADR 0231](0231-macos-x64-cross-build-on-apple-silicon.md), runners only.

## Context

The maintainer asked to move CI and release jobs to Instabox. Its GitHub App
gives each job a fresh machine and deletes it when the job ends. It has Linux
and macOS runner labels. Instabox also sells Windows machines, but its CI has no
Windows runner label ([Instabox CI](https://instabox.sh/docs/use-cases/ci.md)).

## Decision

- Run every Linux job in `ci.yml` and `release.yml` on `instabox-medium`
  (4 vCPU, 8 GiB).
- Build the Linux AppImage in an `ubuntu:22.04` container. Instabox machines run
  Ubuntu 24.04, and building there would require a newer glibc from users.
- Build both macOS installers on `instabox-macos`.
- Keep the Windows jobs on GitHub's `windows-latest` and `windows-2025`.

## Consequences

- The Instabox GitHub App must stay installed on the organization, on a paid
  plan. Without it, jobs stay queued. The Free plan refuses macOS jobs.
- Jobs use the Instabox plan's machine, start and usage limits. The nightly
  schedule starts a preflight machine every 30 minutes.
- `instabox-medium` has 8 GiB of memory, less than GitHub's 16 GiB runner for
  public repositories.
- macOS installers are built with the Xcode that Instabox ships, not the one on
  GitHub's `macos-15`.
- To return to GitHub, restore the earlier `runs-on` labels, remove the
  container and its preparation step, and restore the runner assertions in
  `scripts/auto-release-workflow.test.mjs`.
