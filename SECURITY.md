# Security policy

## Supported versions

Security fixes land on `main` and ship in the next tagged release. Installers are
published as `Emc²-<version>-<os>-<arch>.<ext>`.

| Version | Supported |
| --- | --- |
| 0.1.3 and later | Yes |
| Earlier | No |

## Report a vulnerability

Report privately through GitHub's [private vulnerability
reporting](https://github.com/collection-of-things/emc2/security/advisories/new)
(Security → Advisories → Report a vulnerability). Include the version, the
platform, and the steps or proof of concept that show the problem.

Do not open a public issue for a vulnerability, and do not include mail content,
addresses, account names or credentials in a report. A reproduction against a
throwaway profile is easier to act on than one against real mail.

This is a volunteer project with no bug bounty. Expect an acknowledgement within
a few days and either a fix or an explanation of the risk in the next release.

## In scope

- The desktop app: the native GPUI app in `desktop/gpui-prototype/`, including
  its Windows tray host and installer, macOS app launcher, and Linux launcher.
- The bundled Rust mail service (`server-rs/`), its local HTTP `/api/*`
  endpoints, OAuth callbacks, and `/mcp` endpoint, including authentication,
  Origin, and CSRF checks.
- Credential and storage handling: OAuth tokens (Google and Microsoft Graph),
  IMAP/SMTP passwords, `settings.env`, `key.protected`, and the encrypted
  SQLite mail store (`mail.sqlite`).
- The release installers and the GPUI in-app updater (`desktop/gpui-prototype/src/updates.rs`).

## Out of scope

- Mail providers' own services and the mail servers they run.
- Problems that require an attacker to already hold administrator rights on the
  machine, or to hold the key that decrypts the local mail store.
- Missing hardening with no path to exploit, and reports from automated scanners
  with no reproduction.

## Threat model

This section describes how the project weighs security reports and scan
findings. It supplements the scope above and does not widen it.

### Trust boundaries

1. **Mail content → app.** Bodies, headers, sender formatting, images and links
   are attacker-controlled. Sender HTML is sanitized server-side through the
   allowlist in `shared/mail-content-policy.json` (`server-rs/src/native_reader.rs`)
   and rendered natively by GPUI (`desktop/gpui-prototype/src/reader.rs`).
   Remote images load by default unless the user toggles them off or enables
   Privacy mode ([ADR 0127](docs/adr/0127-default-images-and-flush-mail-list.md)).
2. **Local software and web pages → loopback mail service.** The bundled service
   listens on `127.0.0.1:32145` by default (so registered OAuth redirect URIs
   and saved MCP client configs stay stable across restarts; because loopback
   ports are host-wide, another local OS user could bind the port first).
   `/api/*` checks the `Host` header, an `Origin` allowlist (strictly the
   service's own origin in release builds), the per-launch `X-Desktop-Token`,
   and a CSRF token for mutations.
   Google and Microsoft sign-in start with an authenticated
   `POST /api/oauth/{google,microsoft}/start` that returns a single-use,
   two-minute launch link. Only those launch links and OAuth callbacks skip the
   desktop-token check; callbacks also require OAuth `state` bound to a cookie.
   Pending launches and states are capped per provider (eight each, evicting the
   oldest entry).
3. **Local AI clients → MCP endpoint.** `/mcp` is off by default and uses its own
   loopback, `Host`, `Origin` (absent or `null`), and timing-safe bearer-token
   checks (exempt from `/api/*` desktop-token middleware). The general MCP token
   grants `get_connection_status` only; mailbox access requires a per-agent
   grant token. Destructive mail actions (`archive_email`, `mark_read`,
   `send`/`draft`) create proposals that require explicit user approval in the
   app, and approved `send`/`draft` proposals only create drafts (no MCP tool
   sends mail directly; [ADR 0053](docs/adr/0053-agent-replies-open-as-drafts.md)).
   Workspace metadata actions (`mark_handled`/`unmark_handled`,
   `set_inbox_rule`/`remove_inbox_rule`, `create_project`, `track_commitment`)
   apply immediately within per-assistant quotas and cannot override protected
   security/verification mail.
4. **Desktop window → mail service.** On Windows, the tray host unlocks the
   database key via DPAPI and hands each GPUI window a fresh desktop token
   without exposing `MAIL_DATA_KEY`. On macOS and Linux, the GPUI process
   unlocks the key from Keychain or Secret Service (or, on a fresh Linux profile
   without a usable keyring, the `0600` `mail/key.local` fallback per
   [ADR 0027](docs/adr/0027-linux-local-key-fallback.md)) and passes it to the
   bundled `emc2-mail-service` child process. In `mail.sqlite` (`0600`,
   `PRAGMA secure_delete=ON`), record values are AES-256-GCM encrypted while
   row keys (`kind`, `id`) and per-kind row counts remain in cleartext SQLite
   metadata.
5. **Release channel → installed app.** The GPUI app checks GitHub Releases and
   supports direct in-app updates (`desktop/gpui-prototype/src/updates.rs`),
   verifying each downloaded asset's SHA-256 digest against the release's
   `SHA256SUMS.txt` before applying it. Because `SHA256SUMS.txt` is published
   on the same GitHub Release and macOS builds are ad-hoc signed rather than
   Developer-ID notarized, checksum verification detects transport corruption
   and mismatches but does not independently defend against a compromised
   GitHub Release channel. Windows releases also publish `latest.yml` so
   legacy Electron 0.4.0 installations can upgrade to GPUI.
6. **App → third parties.** Sender logo and favicon lookups contact public
   HTTPS origins for sender domains (including BIMI TXT lookups for the
   registrable domain). AI sorting, attention triage, and configured agent
   providers receive mail content when enabled by the user. Google Calendar
   RSVP and event creation send invitations/responses via Google
   (`sendUpdates=all`) separately from the mail outbox.

### Components

| Component | Code |
| --- | --- |
| Native GPUI UI & reader | `desktop/gpui-prototype/src/` (`reader.rs`, `reader_pane.rs`, `composer.rs`, `settings/`, `theme.rs`, `ui.rs`) |
| Desktop launchers & keys | `desktop/gpui-prototype/src/tray_windows.rs`, `profile_access.rs`, `macos_service.rs`, `desktop_linux.rs` |
| Mail service API & auth | `server-rs/src/app.rs`, `http/middleware.rs`, `http/settings.rs`, `routes.rs`, `mail_actions.rs`, `drafts.rs`, `outbox.rs`, `workspace_backup.rs`, `workspace_edits.rs`, `reply_reminders.rs` |
| Mail content allowlist | `shared/mail-content-policy.json`, `server-rs/src/native_reader.rs`, `server-rs/src/native_privacy.rs` |
| Providers & sync | `server-rs/src/providers.rs`, `providers/{imap,smtp,gmail,microsoft,mime,accounts,oauth,microsoft_oauth}.rs`, `google_calendar.rs`, `ical.rs`, `provider_search.rs`, `history_import.rs`, `sorting.rs`, `logos.rs`, `unsubscribe.rs` |
| MCP & agents | `server-rs/src/mcp.rs`, `mcp/*`, `store/mcp.rs`, `agents.rs`, `store/agents.rs`, `agent_provider.rs`, `desktop/gpui-prototype/src/settings/agents.rs` |
| Storage & maintenance | `server-rs/src/store.rs`, `server-rs/src/store/*.rs`, `server-rs/src/http/maintenance.rs` |
| Updates & release | `desktop/gpui-prototype/src/updates.rs`, `scripts/package-gpui-*`, `.github/workflows/` |
| Satellite clients | `android/`, `website/` |

### Attackers

All of these matter:

- A malicious email sender.
- A web page or unprivileged local process reaching the loopback service or MCP.
- Prompt injection through mail that reaches MCP clients or the AI features.
- A compromised release or update channel.
- Another non-administrator user on the same machine.

### Assets

These assets weigh equally:

- Account credentials and OAuth tokens (Google, Microsoft Graph, IMAP/SMTP).
- Mail content and personal data.
- The ability to send mail or change mailbox state as the user.
- `MAIL_DATA_KEY`, `MAIL_DESKTOP_TOKEN` and MCP tokens.
- `settings.env`.
- The integrity of the installed app and its updates.

### Lower priority

These areas are ranked lower:

- The experimental Android client (`android/`).
- The project website (`website/`).
- Developer and release scripts and CI workflows (`scripts/`, `.github/`).
  The installed app's own update verification (`desktop/gpui-prototype/src/updates.rs`)
  keeps full weight.
- The Linux `key.local` fallback ([ADR 0027](docs/adr/0027-linux-local-key-fallback.md)).
