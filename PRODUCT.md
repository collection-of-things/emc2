# Emc²

<!-- impeccable:product-schema 1 -->

## Platform

Windows, macOS and Linux desktop, plus an experimental standalone Android IMAP/SMTP client. See [Android scope and limits](docs/android.md).

## Stack

Native GPUI desktop app in Rust (`desktop/gpui-prototype/`) with a bundled Rust mail service (`server-rs/`) and local encrypted SQLite persistence, released for Windows, macOS and Linux ([ADR 0227](docs/adr/0227-gpui-rust-replaces-electron.md)). The user explicitly corrected the initial browser implementation and requested a desktop app matching the video frames.

## Product Purpose

Build the email aggregation client demonstrated in Ryan Vogel's supplied video. The user requested real inbox connections with OAuth setup.

## Capabilities and Constraints

One inbox across accounts, split into Primary, Social, Promotions, Newsletters, Transactions and Updates tabs. A small importance marker flags high-relevance mail. Keyboard navigation and account filtering. Teachable sorting. Optional Inbox autopilot uses local or Jev classification to move only new lowest-relevance mail in user-selected non-Primary categories into reversible Handled; it is off by default, skips the first import and never changes provider read or archive state. Gmail OAuth, Microsoft Graph OAuth (Outlook and Microsoft 365) and IMAP/SMTP providers. Installable Windows, macOS and Linux applications with their own runtime and local app-data storage (`0600` encrypted SQLite with `PRAGMA secure_delete = ON`). Optional local MCP access lets AI clients read cached mail and propose drafts or actions through the running app. MCP is off by default, uses encrypted per-agent grant tokens with per-assistant quotas (100 pending proposals, 100 inbox rules, 200 work records), cannot override protected security/verification mail, and never sends mail directly (approved replies open as local drafts). Native Settings covers all 14 sections across 5 groups (Connections, Mail, Assistants, Preferences, System), including Keyboard and mouse (double-click remains the default), Appearance (Light/Dark modes, five selectable design systems, accents, custom themes, transparency), AI and agents, encrypted workspace backups, and About and storage. The reader preserves supported sender formatting through a bounded safe subset (HTML nesting capped at 56 levels); remote images load by default and a toolbar button beside Privacy hides them. While Privacy is on, personal text and quoted reply text are hidden, images start hidden and the same button shows them for that session, and image URLs containing detected private information stay blocked.

The GPUI app includes a direct in-place self-updater in **Settings → About and storage** across Windows, macOS, and Linux. It checks GitHub Releases, verifies each downloaded asset's SHA-256 digest against the release's `SHA256SUMS.txt`, replaces the installed app with automatic rollback on failure, and restarts Emc². Windows releases also publish `latest.yml` for legacy 0.4.0 upgrades. Local source installation remains available for maintainers. macOS releases use explicit ad-hoc signing, without a developer certificate or notarization, and never bypass macOS trust acceptance. See [the source-installation decision](docs/adr/0011-macos-source-installation.md).

This is a maintainer-led open-source project. Public contributions must exclude
personal information, local machine details, credentials and private runtime
data. See [the desktop packaging decision](docs/adr/0001-unsigned-macos-packaging.md)
and [the macOS signature correction](docs/adr/0010-ad-hoc-macos-signatures.md).

## Evidence on Hand

Emc² opens to **Today** by default for confirmed work (Open, Waiting, and Completed tabs); users can change the opening view to **Needs attention**, **Inbox**, or a saved view in **Settings → Inbox**. **Needs attention** uses AI agent triage to surface threads that need action, showing one-line reasons with Reply, Snooze, and Done quick actions (or a direct link to AI settings when no provider is configured). Users confirm
commitments and link their evidence, then explicitly complete, cancel or reopen
each deliverable. Projects group conversations and decisions with approval
before combining accounts. Sent and All cached views expose the imported
evidence; bounded history is never presented as complete. Teach previews scoped
conditions. Agent mail changes require exact proposal review. Separately granted
local creation tools can save single-account projects and open commitments
immediately without per-item review; these permissions are off by default.
Compose supports
Cc and small attachments. The built-in calendar displays date-only deadlines
and optional timed follow-ups, with month and agenda views. Follow-ups stay local
and require explicit rescheduling or clearing; they do not complete commitments.
Plan work adds explicit local sessions to a tracked task. Sessions have their own
planned, finished and removed lifecycle and Busy or Free meaning. Multiple sessions
leave the task deadline, follow-up, completion, history and email unchanged.
Scheduling checks local calendar conflicts only; it excludes Google calendars.
Sessions cannot send invitations or become Google events. Their encrypted saved
state supports read-only recovery after uncertain writes. See
[the local-session decision](docs/adr/0076-local-work-sessions-and-calendar-views.md).
See [the experiment and acceptance examples](docs/confirmed-work-experiment.md).

Cached-mail search supports combined text, quoted phrases, exclusions, sender/recipient/subject/body/account fields, read state, local pins and UTC date boundaries across every connected account and cached mailbox, including Sent, Archive and Snoozed, plus saved local drafts. A new query starts globally; deliberate account, mailbox and mail filters narrow it. Plain unquoted words tolerate one typo only when nothing matches exactly; exact phrases, fields, addresses and exclusions retain their semantics. Search coverage is limited to imported mail and local drafts. Commands opens from the sidebar or Command+K on macOS and Control+K elsewhere. Settings, Compose manages plain-text templates and per-account signatures in the existing encrypted store. Templates append text without replacing a draft; signatures follow the chosen sending account when their suffix is unchanged. Local pins survive sync and do not change provider flags. In-app toasts report later unread arrivals, sending and operation outcomes; errors and delivery warnings require dismissal. Up/Down select closed-list mail while editors and the reader retain their arrow behavior.

qsgWf9eTSH3hwijq.mp4. Full machine transcript in .reference/transcript.txt. Gmail, iCloud, Fastmail, Yahoo, and custom IMAP are described in the video. Cloudflare mailbox creation is a future idea, outside this implementation.

## Brand Commitments

Use a macOS-style interface in light and dark with a collapsible full-height sidebar, per-pane headers, five selectable design systems (Minimal, Skeuomorphic, Glass, Brutalist, Soft), selectable themes and accents, optional OS-material transparency, calm near-neutral working panes, a reading pane beside the list, bottom-right toast notifications, and short, smooth state transitions. Keep compact inbox density available, and preserve keyboard navigation and reduced-motion support. No decorative cards, pills, or slogans. No live browser testing, per user instruction.

## Saved views, contacts and unsubscribe review

Named saved views restore cached-mail searches, accounts, mailboxes, filters
and sort through Commands. Definitions use encrypted local storage; unavailable
accounts or labels prevent opening. Privacy hides names and unfocused queries.

Contacts is a sidebar page with saved contacts, recent recipients and previewed
CSV/vCard imports. Contacts are account-scoped and feed recipient suggestions.
Imports preserve existing contacts and need no provider API credentials.

Reader unsubscribe actions require destination review and explicit confirmation.
Supported actions send an HTTPS request, prepare an unsent mailto draft or check
a manual browser link. Sender-supplied destinations are not authenticated;
unsafe destinations are blocked and uncertain outcomes never retry automatically.
See the [user guide](docs/mail-guide.md#review-unsubscribe-requests) and
[implementation limits](docs/KB.md#reviewed-unsubscribe).

## Undo send

User Send queues an encrypted local snapshot with a configurable Off, 5, 10
(default) or 30 second delay. Undo restores the exact draft before submission.
The app must be running to send. Restarted pending mail requires review, and
unknown outcomes require checking the provider before an explicitly confirmed
resend. There is no recall after provider acceptance. Send later adds local presets and
custom times, with a Scheduled list for edit, cancel and reschedule. Emc² must
remain running and online; sleep, restart and missed offline schedules require
review.
