# Windows GPUI inbox prototype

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

On Windows, the `profile_access` Rust module acquires the Electron profile
lock with `ProfileLock::acquire` and reads the base64 mail key with
`lock.resolve_install_key()`. Keep the lock alive until the Node service
closes the store. This library does not select a profile, launch the service,
or initialize missing encryption files. The inbox demo still uses only its
synthetic profile.

Run the Windows checks from the prototype directory:

```powershell
cargo check --locked
cargo test --locked
cargo test --locked --test profile_access -- --ignored --nocapture
```

The last command needs `npm ci` and `npm run build` from the repository root
and a Windows desktop session. It runs the production Electron startup check
with a fresh temporary `--user-data-dir`, verifies lock exclusion in both
directions, compares the resolved key with Electron's key without printing
either, reads an encrypted synthetic record through the Node API, checks that
missing or damaged key material leaves file hashes unchanged, and reopens the
profile in Electron. Do not run it against an existing user profile.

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
