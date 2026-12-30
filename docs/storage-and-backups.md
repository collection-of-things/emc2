# Local storage and backups

[Back to the README](../README.md#guides)

Understand where Emc² stores data, how it protects credentials and what an
encrypted workspace backup can restore.

## Local storage

Mail, account credentials, rules and sync metadata are AES-256-GCM encrypted in
`mail.sqlite` inside the app-data folder's `mail` directory (`0600` file
permissions, `PRAGMA secure_delete = ON`). Record values are encrypted while
SQLite row keys (`kind`, `id`) and per-kind row counts remain cleartext
metadata. Emc² uses `%APPDATA%\Emc²` on Windows,
`~/Library/Application Support/Emc2 GPUI` on macOS, and
`$XDG_DATA_HOME/emc2-gpui` (normally `~/.local/share/emc2-gpui`) on Linux.

On Windows, the tray host protects the database key with DPAPI through the
profile's `Local State` and passes each GPUI window a fresh per-launch desktop
token without exposing `MAIL_DATA_KEY`. On macOS and Linux, the GPUI process
unlocks the database key from Keychain or Secret Service (or the Linux local
fallback below) and passes it to the bundled `emc2-mail-service` child process.

On Linux, when system encryption is unavailable, a fresh profile may store its
database key in `mail/key.local` with mode `0600` and display a persistent
weaker-protection warning. The database stays encrypted, but anyone who can read
that key can decrypt it. An existing local-key profile keeps using that fallback;
an existing `key.protected` is never replaced or bypassed. See
[the Linux fallback decision](adr/0027-linux-local-key-fallback.md).

Mail and configuration `/api/*` endpoints require a per-launch desktop-session
token, in addition to Host, Origin (strictly the service's own origin in release
builds), and CSRF checks. Active SSE event streams are invalidated immediately
when the desktop session token rotates or is revoked.

### Managed connection settings

Managed Google OAuth and Typesafe connection settings are encrypted in the
mail database with the existing installation key. Startup migrates managed entries
from `settings.env` after committed encrypted readback and preserves unrelated
settings. Launch-environment values retain precedence.

Earlier filesystem or backup copies are not securely erased by migration. Protect
your operating-system account and app-data folder. Never commit them or attach
them to issues.

Ignore rules and packaging exclusions cover local environment files, private keys
and mail databases. `.env.example` contains placeholders only. Review source
changes, commit metadata, logs, screenshots and packaged contents before sharing;
exclusions cannot detect every secret embedded in source.

### Development profiles

`npm run dev` launches GPUI and `server-rs` against an isolated temporary
profile so development never touches your saved desktop accounts.

### Service lifetime

This is a single-user desktop client. On macOS and Linux, the bundled Rust mail
service stops when you close the last window; on Windows, the tray host keeps
it running until you choose **Quit** in the tray menu. Direct in-app updates
run on explicit user action under **Settings → About and storage**.

## Encrypted workspace backups

Workspace backups create a passphrase-encrypted `.emc2-backup` file that works
independently of the original computer's OS key store. Files are limited to
128 MiB.

### Export a backup

1. Open **Settings → About and storage → Encrypted workspace backup**.
2. Enter and confirm a passphrase of at least 12 characters.
3. Choose **Export encrypted backup** and save the `.emc2-backup` file somewhere
   safe. Keep its passphrase separately; it cannot be recovered.

### What a backup contains

Backups include Inbox state, projects, commitments, decisions, sorting rules,
templates, signatures, drafts, and assistant proposals. Settings, sender logos,
contacts, account credentials, OAuth tokens, agent secrets, MCP tokens, and
cached provider mail bodies are not exported. Drafts and history can contain
private text.

This does not back up your mailbox or calendar and does not replace your
provider's own recovery options. Decoded backup records are validated on import
(record IDs, draft IDs, and attachment filenames) before anything is merged.

### Preview and restore

To restore, connect the same accounts first. Enter the backup passphrase, choose
**Open backup and preview**, inspect the counts, then choose **Merge into current
profile**. Exactly one connected account must match each required email address
and provider.

Existing record IDs, templates, signatures and active pin/snooze flags win;
nothing is deleted. Pending/interrupted agent actions return as inactive, unknown
history. Import does not send mail or change your provider mailbox.

Reload afterward to refresh all views. Missing source mail can stay unavailable
after resync, especially if provider message IDs changed.

### Attachment limits

Draft attachments are carried as encrypted backup content and restored as new
account-bound encrypted uploads. Device upload IDs, received attachment caches and
queued/scheduled outbox actions are excluded. Missing or corrupt referenced bytes
stop export.

The encrypted file limit is 128 MiB, including both encoding layers; an oversized
workspace must be reduced before export.
