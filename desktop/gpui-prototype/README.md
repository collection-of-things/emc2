# Windows GPUI inbox prototype

## Opt-in preview

Electron remains the default desktop app. From the repository root on Windows
x64 with the pinned Node major version, `npm ci`, Rust, and MSVC build tools, run:

```powershell
node desktop/gpui-prototype/preview.mjs
```

The preview builds and launches the Rust window without Electron. A separate
Node child runs the existing mail service on loopback with its normal desktop
session-token and CSRF checks. This command accepts no
profile path: it creates a temporary encrypted profile with one synthetic
message and removes it when the window closes. It cannot open saved profiles
or connect real accounts. Close Electron before starting the preview: both use
the registered Google OAuth callback on loopback port 32145. Add account and
Sync exercise the normal routes with synthetic providers only; never enter
real credentials. The launcher owns the profile/key handoff and keeps
the database key out of the GPUI process.

Open a message with Enter or a double-click. The native reader supports
headings, emphasis, lists, tables, browser links, and remote bitmap images.
Images are on by default; the Images toggle saves the normal preference under
`%LOCALAPPDATA%\Emc2 GPUI Preview`. Privacy starts off. When enabled, it masks
inbox details and redacts the reader using the shared mail rules. Images start
off in each Privacy session; turning them on there does not change the saved
preference. Unsupported formatting falls back to plain text when no supported
content can be shown.

The preview uses the dark Graphite shell with a branded rail and a shared
Privacy/Images toolbar. The Inbox fills the workspace until a reader,
or account form opens beside it. Tab through the Inbox categories,
mail actions and account controls; Enter or Space activates the focused
control. **New message** opens the floating plain-text composer;
**Drafts** opens saved drafts and Outbox status in the same card. **Send**
queues delivery. Trash has a confirmation with Escape to cancel.
Sync is at the bottom of the rail. For now, the Workspace labels and account
list are informational; search, advanced filters and other Electron-only
surfaces are not present in the preview.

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
