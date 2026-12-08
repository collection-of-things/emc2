# ADR 0227: GPUI and Rust replace Electron

Status: Accepted

## Context

Release 0.5.0 ships the native GPUI app in `desktop/gpui-prototype/` with the
bundled Rust mail service from `server-rs/` on Windows x64, macOS arm64 and
x64, and Linux x64. Repository guidance still described an Electron app.

## Decision

The GPUI app and the Rust mail service are the released desktop app. Build
desktop features and fixes there.

Keep the Electron app (`desktop/*.ts`) and the Node service (`server/`) in the
repository for the browser target, the Windows GPUI source preview and the
upgrade from Electron 0.4.0. Do not release Electron installers. On Windows,
the GPUI installer replaces a per-user Electron installation and keeps its
profile and key; an all-users Electron installation stays installed and setup
tells the user an administrator can remove it. On macOS
and Linux, GPUI uses its own profile and leaves the Electron profile in place.

Earlier ADRs that describe Electron behavior stay as history and still apply to
the code they name.

## Consequences

The GPUI app has no in-app updater; users install newer releases over it.
Windows releases keep `latest.yml` so Electron 0.4.0 can offer the upgrade.
Interface or service changes that the desktop app needs land in Rust, with Node
changes only where the browser target also needs them.
