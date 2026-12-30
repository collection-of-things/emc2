# Emc² GPUI desktop app

Emc² ships as a native GPUI desktop application in Rust (`desktop/gpui-prototype/`)
paired with the bundled Rust mail service (`server-rs/`) and AES-256-GCM
encrypted SQLite storage (`0600` file permissions, `PRAGMA secure_delete = ON`).
No browser, terminal, or Node runtime is required to run the installed app.

## Local development

From the repository root with Rust 1.99 and Node 24:

```sh
npm ci
npm run dev          # Builds and launches GPUI + server-rs on an isolated temporary profile
npm run test:rust    # Runs server-rs and desktop/gpui-prototype tests serially (-j 1)
```

Use `npm run dev -- --check-startup` to verify `server-rs/` starts and serves
`/api/state` without opening a window, or `npm run dev -- --release` for a
release build. Set `EMC2_GPUI_APPEARANCE` to `light` or `dark` before launch
for reproducible captures.

## Architecture and UI

- **Default landing and workspace:** Opens to **Today** by default (Open,
  Waiting, and Completed tabs for confirmed work); configurable under
  **Settings → Inbox**. **Needs attention** uses AI agent triage with one-line
  reasons and **Reply**, **Snooze**, and **Done** quick actions when an AI
  provider key is configured.
- **Design system and typography:** Canonical tokens live in `src/theme.rs` and
  shared controls in `src/ui.rs` (see [DESIGN.md](../../DESIGN.md)). Windows
  and Linux embed variable **Geist**; macOS uses native **SF Pro**
  (`.SystemUIFont`); all platforms embed **Geist Mono** for counts, dates, and
  shortcuts. **Settings → Appearance** offers System, Light, and Dark modes,
  five selectable design systems (**Minimal** default, **Skeuomorphic**,
  **Glass**, **Brutalist**, **Soft**), preset themes, accents, custom JSON
  themes, and optional transparency.
- **Settings parity:** Five groups (Connections, Mail, Assistants, Preferences,
  System) cover all 14 native sections with a live rail filter, including
  Accounts, AI and agents, Phone access, Google and Microsoft connections,
  encrypted workspace backups, and direct in-app updates.
- **Reader, privacy, and attachments:** Sender HTML is sanitized server-side
  through `shared/mail-content-policy.json` (with HTML nesting capped at 56
  levels). Remote images load by default; Privacy mode masks identities/logos,
  starts with images hidden, and suppresses quoted reply text in the composer.
  Attachment filenames strip Unicode bidi/format controls and path separators;
  desktop downloads use `0600` temp files and add `com.apple.quarantine` on
  macOS.
- **Updates:** **Settings → About and storage** checks GitHub Releases and
  supports direct in-place self-updating across Windows, macOS, and Linux,
  verifying each asset's SHA-256 digest against `SHA256SUMS.txt` with automatic
  rollback on failure.

## Windows x64

On Windows, the small Win32 tray host (`tray_windows.rs`) unlocks the profile
key via DPAPI (`Local State` in `%APPDATA%\Emc²`) and launches the bundled
`emc2-mail-service.exe`, handing each GPUI window a fresh per-launch desktop
token without exposing `MAIL_DATA_KEY`. Closing the window exits the GPUI
process while the tray host keeps background sync running; use **Quit** in the
tray menu to finish admitted mail work and exit.

Package the Windows NSIS installer from the repository root with Rust, MSVC
build tools, Node 24, and NSIS:

```powershell
npm ci
npm run package:gpui
```

Run tests serially on Windows:

```powershell
cargo test --locked -j 1 --manifest-path desktop/gpui-prototype/Cargo.toml
```

## macOS

See the [macOS installation guide](../../docs/install.md#macos) to install or
build the GPUI DMG for Apple silicon (`aarch64-apple-darwin`) or Intel
(`x86_64-apple-darwin`). Emc² stores its encrypted profile in
`~/Library/Application Support/Emc2 GPUI` and protects its key in Keychain.
Closing the last window quits GPUI and its bundled Rust mail service.

## Linux x64

Make the release AppImage executable and open it. It starts and stops its own
Rust mail service; Wayland and X11 are enabled and a working Vulkan driver is
required.

Linux GPUI uses `$XDG_DATA_HOME/emc2-gpui` (normally `~/.local/share/emc2-gpui`).
The mail key is kept in an unlocked Secret Service keyring when available. A
fresh profile without one falls back to a `0600` private local key
(`mail/key.local`) and shows a warning; existing keyring profiles never fall
back.

To build from source on Ubuntu:

```sh
sudo apt-get install clang cmake pkg-config libfontconfig1-dev libfreetype-dev libssl-dev libwayland-dev libx11-dev libxcb1-dev libxcb-xfixes0-dev libxkbcommon-dev libxkbcommon-x11-dev
export CARGO_TARGET_DIR="$PWD/desktop/gpui-prototype/target"
cargo build --release --locked --manifest-path desktop/gpui-prototype/Cargo.toml --bin emc2-gpui-prototype
cargo build --release --locked --manifest-path server-rs/Cargo.toml
"$CARGO_TARGET_DIR/release/emc2-gpui-prototype" --user-data-dir "$(mktemp -d)"
```

To package those binaries with the release version from `package.json`, run
`bash scripts/package-gpui-linux.sh "$CARGO_TARGET_DIR/release" /path/to/appimagetool`
with Node and the x64 appimagetool version pinned in the release workflow.
Run the AppImage with `--check-startup --user-data-dir PATH` for an isolated
startup check that queries the bundled mail service without opening a window.
