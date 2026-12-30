# Build and verify Emc²

[Back to the README](../README.md#guides)

Run source commands from the repository root. CONTRIBUTING.md is the authority for
setup, required checks, coordination and releases.

## Development

Released desktop builds are the native GPUI app in `desktop/gpui-prototype/`
(Rust) with the bundled Rust mail service in `server-rs/` and encrypted SQLite
storage (`0600` permissions, `PRAGMA secure_delete = ON`). Build, run and test
them with the [GPUI guide](../desktop/gpui-prototype/README.md) and the source
builds in [Install Emc²](install.md). The original interface was based on Ryan
Vogel's video.

Use Rust 1.99 via rustup and Node 24.22.1 or a newer 24.x from `.nvmrc` for
development:

```sh
npm ci
npm run dev          # Builds and launches GPUI + server-rs on an isolated temporary profile
npm run test:rust    # Runs server-rs and desktop/gpui-prototype tests serially (-j 1)
npm test             # Runs scripts/*.test.mjs serially
```

`npm run dev` builds and launches the native GPUI app against `server-rs/` on
an isolated temporary profile so development never touches saved accounts. Use
`npm run dev -- --check-startup` to verify `server-rs/` starts and serves
`/api/state` without opening a window, or `npm run dev -- --release` for a
release build. OAuth uses the same
[callback registration](accounts.md#advanced-google-oauth-setup) in development
(`127.0.0.1:32145`).

Package desktop installers locally with `npm run package:gpui` (Windows NSIS),
`bash scripts/package-gpui-macos.sh <target>` (macOS DMG), or
`bash scripts/package-gpui-linux.sh <binary-directory> <appimagetool>` (Linux
AppImage).

## CI

[CI](../.github/workflows/ci.yml) runs type checks and tests on ready pull
requests to `main` and on later updates. Drafts and documentation-only changes are
skipped. Manual dispatch is also available.

Local verification remains documented in [CONTRIBUTING.md](../CONTRIBUTING.md).

[Build installers and release](../.github/workflows/release.yml) runs on eligible
pushes to `main`. It tests, builds and packages Windows x64, macOS arm64, macOS
x64 and Linux x64, then publishes after all four platforms and asset validation
pass. macOS and Linux also run isolated startup checks.

The same workflow publishes versioned nightlies from `main` when there are
new commits and six hours have elapsed. Nightly installers share the stable
app's identity and data. Opt in to nightly offers under **Settings → About and
storage**.

Use `[skip release]` in the merge title when a change must not publish a release.
The workflow also supports an authorized manual run on an existing stable version
tag. See [CI and releases](../CONTRIBUTING.md#ci-and-releases) for the conditions
and merge requirements.

Installer artifacts expire after one day. Manual release execution consumes runner
time and artifact storage, so dispatch requires explicit authorization. Repository
Actions enablement and required-check settings are separate from these source
files.

See [the workflow contract](KB.md#ci).

## Contributing

See [CONTRIBUTING.md](../CONTRIBUTING.md) for setup, verification and pull
requests. AI contributors must also read the project instructions in
[AGENTS.md](../AGENTS.md).

## Releasing

Release and publish commands require explicit authorization. Follow [CI and
releases](../CONTRIBUTING.md#ci-and-releases) for the current procedure. Eligible
pushes to `main` can publish automatically; use `[skip release]` when merging must
not publish.

Manual dispatch requires an existing stable `v<major>.<minor>.<patch>` tag
matching `package.json`. A tag push alone starts no workflow.

New installer filenames use the GitHub-safe `Emc2-` prefix; the application name
stays Emc². Linux x64 installers end in `linux-x86_64.AppImage`. CI validates
release assets and publishes `SHA256SUMS.txt` (plus `latest.yml` on Windows for
legacy 0.4.0 upgrades). See [ADR 0039](adr/0039-release-update-assets.md).

The Windows installer is unsigned, so Windows SmartScreen can warn on first run.
macOS releases are ad-hoc signed and not notarized. Installed GPUI builds on
Windows, macOS, and Linux support direct in-place self-updating under
**Settings → About and storage** (`desktop/gpui-prototype/src/updates.rs`): the
app checks GitHub Releases, verifies each downloaded asset's SHA-256 digest
against `SHA256SUMS.txt`, replaces the installed app with automatic rollback on
failure, and restarts Emc². Installing a newer version over an older one keeps
your mail and settings. Native update/restart acceptance requires separate
testing.

## Verification

Follow [required verification](../CONTRIBUTING.md#verify) and the
[installed smoke recipe](installed-smoke.md) for current work:

- `cargo test --locked -j 1 --manifest-path server-rs/Cargo.toml` covers the
  Rust mail service, encrypted SQLite store, MIME parsing and headers-only
  fallback, provider clients, outbox dispatch, workspace backups, and MCP
  authentication and quotas.
- `cargo test --locked -j 1 --manifest-path desktop/gpui-prototype/Cargo.toml`
  covers the GPUI desktop app, design system contrast checks, Settings rail and
  controls, reader/composer formatting and privacy mode, and the in-app updater.
- `npm test` runs `scripts/*.test.mjs` serially for packaging, release workflow,
  commit-email hygiene, and website download/release helpers.
- `node scripts/check-mcp.mjs` verifies an isolated MCP initialize/tools-list
  handshake and confirms unauthenticated requests return `401`.

Real account sign-in, mailbox operations, delivery, and native installer
acceptance remain unverified until run on the target OS with explicit scope.
