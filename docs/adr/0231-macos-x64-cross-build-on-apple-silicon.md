# ADR 0231: Build the macOS x64 installer on Apple silicon

Date: 2026-12-09
Status: Proposed
Amends: [ADR 0065](0065-github-hosted-runners.md), its macOS x64 runner only.

## Context

The macOS x64 release job ran on GitHub's `macos-15-intel` runner and was the
slowest release job: 21–26 minutes, almost all of it in `cargo build`, while
the same build for arm64 took about 11 minutes on `macos-15`. The native GPUI
packaging needs no x64 Node or npm install, so the job only cross-compiles
Rust, packages a DMG and runs the startup check.

## Decision

- Run the macOS x64 release job on `macos-15` and cross-compile
  `x86_64-apple-darwin`, as [ADR 0061](0061-all-ci-on-blacksmith.md) did for
  Blacksmith.
- Install Rosetta when it is missing, and set `EMC2_REQUIRE_STARTUP_CHECK=1` so
  `scripts/package-gpui-macos.sh` fails instead of skipping the startup check
  when the runner cannot run the x64 app.
- Keep the `lipo -verify_arch x86_64` checks, ad-hoc signing, DMG verification
  and artifact gates unchanged.

## Consequences

- The release no longer waits on the slower Intel runner.
- As in ADR 0061, macOS x64 coverage is Rosetta translation, not Intel
  hardware. Problems that appear only on real Intel Macs need an installed
  check on an Intel Mac.
