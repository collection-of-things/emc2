# Emc² GPUI desktop app

## macOS installer

See the [macOS installation guide](../../docs/install.md#macos) to build the GPUI
DMG for Apple silicon or Intel. The bundled app launches the Rust mail service
without Electron or Node.

## Linux x64

Make the release AppImage executable and open it. It starts and stops its own
Rust mail service; Node and Electron are not needed. Wayland and X11 are
enabled. A working Vulkan driver is required.

Linux GPUI uses a separate profile at `$XDG_DATA_HOME/emc2-gpui` (normally
`~/.local/share/emc2-gpui`). It does not migrate Electron profiles. The mail
key is kept in an unlocked Secret Service keyring when available. A fresh
profile without one falls back to a private local key and shows a warning;
existing keyring profiles never fall back.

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

## Windows preview

From the repository root on Windows
x64 with the pinned Node major version, `npm ci`, Rust, and MSVC build tools, run:

```powershell
node desktop/gpui-prototype/preview.mjs
```

The preview builds the Rust tray host and window, then starts in the Windows
notification area without opening a window. Left-click its icon or use
**Open** in the tray menu. Closing the window exits the GPUI process; the
small Win32 host and one Node mail service stay running for sync. Launching
again opens or focuses the existing tray's window without changing profiles.
Use **Quit** in the tray menu to finish admitted mail work and release the
profile. Both the window's close button and tray **Quit** ask before discarding
unsaved edits. Choosing **Keep editing** leaves the window and service running.
Unsent pending mail is held for review rather than sent at quit.
On reopening, use **Drafts → Outbox** to send, edit, or discard a held message.
The resident service also runs a sync every five minutes, as Electron does,
so an IMAP connection that exhausted its retries can recover while hidden.

The service runs on loopback with normal desktop-token and CSRF checks. Each
window gets a fresh token and never receives the database key. With no
arguments the tray uses a temporary encrypted profile with one synthetic
message and removes it when the service exits. The synthetic tray uses a
separate loopback port, so it can run alongside Electron. Close Electron
before starting with `--profile`: that mode needs the profile lock and the
registered Google OAuth callback on loopback port 32145. In synthetic mode,
Add account and Sync use synthetic providers only; never enter real credentials.
When using `--profile`, launch with `NODE_EXTRA_CA_CERTS` if the mail server
requires your private CA. The preview preserves CA trust settings, not
settings that disable TLS certificate verification.

Open a message with Enter or a double-click. The native reader supports
headings, emphasis, lists, tables, browser links, and remote bitmap images.
Images are on by default; the Images toggle saves the normal preference under
`%LOCALAPPDATA%\Emc2 GPUI Preview`. Privacy starts off. When enabled, it masks
inbox details and redacts the reader using the shared mail rules. Images start
off in each Privacy session; turning them on there does not change the saved
preference. Unsupported formatting falls back to plain text when no supported
content can be shown.

The preview uses a compact neutral shell with a branded rail and a shared
Privacy/Images toolbar. It starts in the system appearance; the header sun/moon
control switches modes for this preview session. For reproducible captures,
set `EMC2_GPUI_APPEARANCE` to `light` or `dark` before launch. Host Grotesk and
Geist Mono are embedded with their SIL Open Font Licenses; no font download or
installation is required. The Inbox fills the workspace until a reader
or account form opens beside it. Full-width mail shows sender, subject and
snippet in one 38px row; the split inbox uses 54px two-line rows. Categories
and selected mail use quiet blue fills. Sender logos use the authenticated
logo service, falling back to stable colored initials for personal addresses,
missing logos or offline use. Pattern-painted SVGs also fall back to initials
because the renderer cannot bound their intermediate tile allocations from
the output size; ordinary vector/gradient SVGs and raster favicons remain supported.
The SVG preflight follows complete mask/clip chains and filter-image roots,
limiting traversal to 32 levels and 4,096 visits; overcomplex logos use initials.
Unread dots sit beside the avatars. Hovering a
full-width row reveals Archive, Snooze, Read/Unread, Pin and Trash actions;
the existing keyboard shortcuts and action toolbar remain available. Hover
actions verify the rendered account/message identity again at click time,
discarding stale listeners after a list refresh or filter change.
Privacy hides sender identities and logos; turning Images off hides logos too.
The list toolbar combines Select all and mail actions. Reader icons are quiet
at rest, with a hover wash and an accent keyboard-focus outline. Compact Reply
and Forward buttons sit below the measured message body; Reply opens the
existing inline composer. The subject is 28px medium, body text is 15px/1.65,
and metadata is 10px mono. Secondary controls are flat at rest, while primary
actions remain filled. Inputs retain a functional boundary. The message editor
shows typing focus with its existing 1px border in a muted neutral color and
the caret, without an outer halo. Other inputs and controls retain their 2px
accent focus ring with a 2px gap. Validation borders remain visible; field
minimums and editing behavior are unchanged. See
[ADR 0167](../../docs/adr/0167-gpui-quiet-message-focus.md).
Only the Message editor matches the reader's Host Grotesk, 15px/1.65 and
body-ink color. Its neutral caret requests 500ms blink intervals while focused
and resets to visible on typing, navigation or click. Presentation can lag the
timer on a busy renderer. Windows' no-blink preference keeps the caret steady.
Other fields keep their existing
typography and caret. Padding, corners and minimum height are unchanged;
text wraps according to its new metrics. See
[ADR 0168](../../docs/adr/0168-gpui-message-writing-typography.md).
The expanded From menu aligns with the input column and leaves clearance for
the trigger's focus outline. Inline Reply reveals its final card after the
initial draft/Outbox load, so its bottom corners and gutter are visible when
the card fits the reader. Longer replies remain scrollable. These local fixes
do not change the approved pane or control radii; see
[ADR 0166](../../docs/adr/0166-gpui-local-layout-consistency.md).
On Windows, the app header contains the window controls in place of a separate
title bar.
The sidebar and header share a neutral frame around an inset, flat mail
viewport with an 8px frame gap and 12px radius. Only its category rail uses
inset-derived corners: the first tab sits 8px from both the top and left
outer edges (1px border plus 7px padding), with a 4px radius derived as
`max(0, 12px − 8px)`. Its top-left corner is concentric with the mail pane.
Buttons and search fields retain their original 10px corners; primary
actions retain 12px corners. Dialogs and the composer retain their original
20px corners and 16px padding. These controls do not inherit mail-pane geometry.
Search is centred on the window, 180px to 480px wide. Rail headings are
compact group labels, accounts use provider icons, zero counts are
hidden and the footer shows one sync line
([ADR 0169](../../docs/adr/0169-gpui-centred-search-brand-rail.md)).
The header is 40px. On Windows the frame is 80% opaque over an acrylic
blur unless Transparency effects is off; panes stay opaque
([ADR 0170](../../docs/adr/0170-gpui-slim-header-translucent-frame.md)).
The rail is 208px wide with 30px navigation rows. See
[ADR 0163](../../docs/adr/0163-gpui-lumen-design-system.md) and the geometry
scope correction in [ADR 0165](../../docs/adr/0165-gpui-mail-pane-corners-only.md),
which supersedes the broader geometry changes in ADR 0164.
Tab through the Inbox categories,
mail actions and account controls; Enter or Space activates the focused
control. **New message** opens the floating plain-text composer;
**Drafts** opens saved drafts and Outbox status in the same card. **Send**
queues delivery. Trash has a confirmation with Escape to cancel.
Sync is at the bottom of the rail. The Workspace labels and account list are
informational. The toolbar searches cached mail and supplies the native
preview's mail filters.

## Benchmark harness

This standalone experiment measures the RAM cost of replacing the Emc² desktop
frontend. It opens a read-only Primary inbox view with a virtualized list and
a resizable reader. Use Up and Down to select, Enter or double-click to open,
and Escape to close a message.

From the repository root on Windows x64 with the pinned Node version, installed
JavaScript dependencies, Rust, and the MSVC build tools:

```powershell
node desktop/gpui-prototype/run.mjs
```

The launcher opens a fresh encrypted database with 5,000 synthetic messages and
four accounts. It serves them through the existing loopback mail API, with all
writes and provider calls blocked. The native reader handles the fixture's
headings, bold text, lists, and table. Use the main Emc² app for real mail.

## Existing Electron profile access

Close Electron completely, then explicitly opt in on Windows:

```powershell
node desktop/gpui-prototype/preview.mjs --profile
```

This opens `%APPDATA%\Emc²\mail\mail.sqlite` under the current Windows
user. It shares the existing encrypted store, not a copy. Sync and send use
the saved accounts; changes are visible when Electron reopens the profile.
The Node service holds the Electron singleton lock throughout its lifetime.
Missing, unsupported or unreadable protection stops startup without creating a
profile or replacing the key. The preview reads connection settings without
replacing `settings.env` or migrating its contents. Change those settings in
Electron. Use the no-argument command for synthetic testing.

Run the Windows checks from the prototype directory:

```powershell
cargo check --locked
cargo test --locked
cargo test --locked --test profile_access -- --ignored --nocapture --test-threads=1
cargo test --locked --test tray_lifecycle -- --ignored --nocapture --test-threads=1
```

The profile-access test needs `npm ci` and `npm run build` from the repository root
and a Windows desktop session. It runs serially because Electron and the
profile preview both use loopback port 32145. It runs the production Electron startup check
with a fresh temporary `--user-data-dir`, verifies lock exclusion in both
directions, compares the resolved key with Electron's key without printing
either, reads an encrypted synthetic record through the Node API, checks that
missing or damaged key material leaves file hashes unchanged, and reopens the
profile in Electron. It also starts the opt-in service against a disposable
`APPDATA`, saves a synthetic draft through the GPUI API, checks the three
protected settings files byte-for-byte, and reads back the draft under Electron.
The Electron fixture releases its lock only on a command over a dedicated
pipe. The test checks that Electron is alive and still holds the lock before
and after the GPUI refusal.
Do not run it against an existing user profile.

The tray test needs `npm ci`, a logged-in Windows desktop with Explorer and
port 32145 free for a dummy Electron listener. It uses a synthetic profile,
checks that its service starts on a different port, checks the authenticated
listener stays online when the frontend process exits, checks second-launch
handoff, and waits for the tray and service to stop. The fixture puts the
synthetic profile in its own temporary directory and requests tray shutdown
before cleanup if an assertion fails. For a manual tray check,
start without `--profile`, open from the tray, close the window, confirm
`emc2-gpui-prototype.exe` exits in Task Manager, reopen from the tray and use
**Quit**. Then check that `emc2-preview-tray.exe` and its Node service exited.

## Windows result

These measurements are from the earlier Needs attention prototype at
`0c322bf`. The current Primary inbox has its own benchmark command below.

| State | Electron + Node | GPUI + Node | Private RAM saved |
| --- | ---: | ---: | ---: |
| Settled inbox | 216.6 MiB | 109.6 MiB | 107.0 MiB (49%) |
| Formatted email open | 222.4 MiB | 111.4 MiB | 111.0 MiB (50%) |

The GPUI window used 23.0 MiB at idle and 24.9 MiB with the reader open. The
mail service settled near 86 MiB with either frontend. In the first run, a
five-second startup wait caught the service shedding roughly 100 MiB inside
the sample window. The table uses a fresh three-pair run with longer idle
settling, including before opening the reader.

## Repeat the memory comparison

```powershell
node desktop/gpui-prototype/run.mjs smoke
node desktop/gpui-prototype/run.mjs benchmark
```

The smoke test sends Windows keyboard input to both apps. Add `--automated`
after `smoke` to open the message through the benchmark's test controls without
depending on keyboard focus.
Leave the test windows alone until it finishes. The benchmark starts a fresh
copy of the same Node mail service for every launch across three pairs and
alternates launch order. The Electron window loads
the repository's production React assets in a sandboxed wrapper with a minimal
desktop bridge. Both windows show Primary at a 1440 × 900 content size
and open the same formatted message. The wrapper checks the rendered list and
table before reporting readiness.

The inbox settles for 20 seconds after it loads, and the reader settles for
five seconds after it opens. The runner takes five Windows private working-set
samples per state and reports the median of the three run medians for each app.
It includes the frontend's process tree and the Node service. The counters
measure private pages resident in system RAM. They exclude shared pages and GPU
memory. Per-sample readings and private committed memory are also recorded in
`results/windows-memory.json`. The benchmark covers the synthetic inbox and
reader. The shipping Electron wrapper, full HTML and CSS compatibility, sync,
and real accounts have their own costs.
