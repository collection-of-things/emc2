# ADR 0236: Run Linux pull-request CI on Instabox

Date: 2026-12-25
Status: Proposed
Amends: [ADR 0065](0065-github-hosted-runners.md) and
[ADR 0105](0105-automatic-public-pr-ci.md), Linux pull-request runners only.

## Context

The maintainer asked to move CI to Instabox. Its GitHub App gives each job a
fresh Ubuntu 24.04 machine with the tools of GitHub's `ubuntu-24.04` image and
deletes it when the job ends. It offers Linux and macOS runner labels, but no
Windows label ([Instabox CI](https://instabox.sh/docs/use-cases/ci.md)).

## Decision

- Run every Linux job in `ci.yml` on `instabox-medium` (4 vCPU, 8 GiB), the only
  size available on every Instabox plan.
- Keep the Windows CI jobs on GitHub's `windows-latest`.
- Leave the release workflow on GitHub-hosted runners.

## Consequences

- The Instabox GitHub App must be installed on the organization. Without it,
  Linux jobs stay queued.
- Linux jobs use the Instabox plan's machine, start and usage limits. The Free
  plan allows one machine at a time, so Linux jobs run one after another.
- `instabox-medium` has 8 GiB of memory, less than GitHub's 16 GiB runner for
  public repositories.
- To return to GitHub, set `runs-on` back to `ubuntu-latest`.
