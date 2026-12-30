# Changelog

Entries describe user-visible changes. Published versions are newest first.
[Legacy development notes](docs/changelog-legacy.md) preserve the earlier
unversioned history without treating it as a release record.

<!-- coderabbit-ai-generated:v1 -->

<!-- coderabbit-ai-generated-section:v1:10a62c2f2d2afe77c5bf0f5fc94b37678824483358a7fec6cf871a95dbeb33d9 -->

<!-- coderabbit-ai-generated:v1 -->

<!-- coderabbit-ai-generated-section:v1:2548ff6ff60a7e641b103dd2390c90fd86774099f2aaf599ea0ea6de8b42b846 -->

## Unreleased

## 0.6.0 - 2026-12-31

### Added

- New messages, replies and forwards start with the sending account's saved signature, and the composer can insert your saved templates.
- New mail now shows in-app notices, desktop notifications and sounds, following your notification settings, and archiving, snoozing or deleting shows a confirmation.
- Recipient suggestions can be hidden from the composer without changing contacts or recent recipients, then restored from Contacts > Hidden. Only To and Cc addresses from accepted sends feed recent suggestions. ([#258](https://github.com/collection-of-things/emc2/issues/258))
- Saved views and Auto Labels can be pinned together in the GPUI sidebar with reliable startup, history, reordering, and privacy-safe names. ([#322](https://github.com/collection-of-things/emc2/issues/322))

### Changed

- Menus, dialogs, the composer, sections and settings now animate both open and closed, continue smoothly when interrupted, and stay instant for keyboard shortcuts.
- The landing page has a larger hero, a deeper privacy section, a Commands window on Ctrl K / ⌘K and an on-page keyboard for trying the app's shortcuts. The FAQ now explains in-app updates.

### Fixed

- Design systems, themes and density now apply to the whole app, and buttons, segmented controls and shadows look consistent in light and dark mode.
- The composer no longer loses the first characters typed while it opens.
- Formatted emails now keep the sender's layout: nested layout tables no longer appear as boxes, columns and icons keep their sizes, hidden duplicate text stays hidden, and buttons, colors, alignment and spacing are shown, with text kept readable in light and dark mode.
- Emails that style themselves with style blocks, background images, side-by-side columns or cells spanning several rows now show their desktop layout, and wide data tables scroll instead of breaking words.
- Settings, account and project fields now show a blinking caret and support mouse selection, copy and paste, input methods and spaces on Windows.
- The macOS-style window buttons now close, minimize and maximize the window on Windows.

## 0.5.11 - 2026-12-25

### Added

- GPUI Settings > Appearance now offers System, Light and Dark mode, the Lumen, Graphite, Midnight and Forest themes, and seven accent colors, saved across restarts.
- GPUI Settings > Appearance now adds window transparency and opacity, side-by-side vs full-width reading pane, full-width reader toolbar modes, inset vs flush viewport edges, comfortable vs compact density, and macOS/Windows window control style and placement, saved across restarts.
- GPUI Settings > Appearance now supports creating, importing, editing, duplicating, exporting, and deleting up to 32 custom themes with live preview and `.emc2-theme.json` file support.
- Added direct in-place self-updating in Settings -> About and storage across Windows, macOS, and Linux, downloading SHA-256 verified release payloads, replacing the installed app with automatic rollback on failure, and restarting Emc2 without requiring a new installer.
- Replace the remaining Electron placeholders in GPUI Settings and Agent review with native editors and approve/reject controls backed by the Rust mail service.
- Settings > Accounts again lists every supported provider with inline setup inside Settings, and connected accounts regain Rename, Retry connection, Reconnect with Microsoft, Disconnect and History import controls.
- Settings > Google and connections, Phone access, and Sender logos in the GPUI app now match the Electron setup guides, Microsoft OAuth configuration (persisted by `server-rs`), connection help, refresh/browser-host guidance, and company logo disclosure.
- Settings > Notifications in the GPUI app now has per-account new-mail policies (All mail, Needs attention, Off), quiet hours with a time zone, sender and conversation exceptions, and the Electron delivery controls: in-app and desktop switches, position, duration, sender/subject/preview details, click to open, new-mail sound with a custom audio file, a notification preview and Reset notification defaults.
- Completed full Rust mail-service parity (`server-rs/`) including inbox-tab overrides, sent no-reply reminders, per-account notification policies, IMAP folder browsing and UID MOVE, resumable history import, Microsoft/Outlook OAuth with Graph mail sync/actions/send/search, and auto-labels. ([#406](https://github.com/collection-of-things/emc2/pull/406), [#407](https://github.com/collection-of-things/emc2/pull/407), [#408](https://github.com/collection-of-things/emc2/pull/408), [#409](https://github.com/collection-of-things/emc2/pull/409), [#410](https://github.com/collection-of-things/emc2/pull/410), [#411](https://github.com/collection-of-things/emc2/pull/411), [#416](https://github.com/collection-of-things/emc2/pull/416))

### Changed

- Redesigned Needs attention to use AI agent triage with one-line reasons, Reply/Snooze/Done quick actions, and a direct setup state linking to AI settings when no provider is configured.
- Clicking Drafts in the GPUI desktop app now opens a dedicated full-page Drafts and Outbox section instead of embedding the drafts list in the email composer.
- Refined the native GPUI interface with Phosphor Regular outline icons, aligned sidebar navigation with Accounts in the main flow, branded New message CTA, concentric 12px/4px viewport corners, opaque Windows frame antialiasing, O(1) cached sidebar/tab counts per frame, tuned SQLite pragmas, and thin-LTO release builds. ([#417](https://github.com/collection-of-things/emc2/pull/417))
- Removed legacy Electron, React, and Node mail-service code and updated the release pipeline to test and ship only the native GPUI + Rust installers. ([#413](https://github.com/collection-of-things/emc2/pull/413), [#414](https://github.com/collection-of-things/emc2/pull/414))
- Standardized the GPUI desktop UI around a single canonical design system: concentric pane/tab corners, Inter on Windows and Linux, native SF Pro on macOS, crisp neutral light and near-black dark palettes, and shared GPUI UI primitives (`desktop/gpui-prototype/src/ui.rs`). Added `npm run dev` targeting GPUI + `server-rs/` directly and added Rust `server-rs/` and GPUI Linux/Windows test gates to PR CI.

### Fixed

- Show a red bottom-left refresh error toast that clears on recovery, open on Today by default, speed up cold inbox startup by persisting encrypted `mailSummary` cache records and prewarming on boot, navigate to global mail search results from Settings and workspace pages, add inline Projects creation and Recent-to-Saved Contacts saving, and drive GPUI animation frames reliably when animations are enabled.
- Improved dark-mode contrast and visual hierarchy across the native GPUI desktop interface (toggle switches, segmented controls, sidebar selection, and translucent dark window frame).
- Fixed GPUI sender/company logos, connected-account and provider icons, centered Settings and empty-state layouts, stabilized Appearance card widths, switched Windows/Linux UI typography to Geist, added smooth switch/button/dropdown animations, and moved the sidebar toggle beside the Emc² logo.
- Windows GPUI system tray icon registration now retries when Explorer is busy, falls back to the embedded Emc² icon at small tray size, allows `TaskbarCreated` across UIPI, and exits cleanly on window close if no tray icon is available.
- Added shared animated GPUI dropdown and disclosure primitives, upgraded sidebar folds, composer undo-delay, Jev provider dropdown, and template disclosures, and added Settings back/forward/close navigation chrome.

## 0.5.1 - 2026-12-09

### Beta

- **Emc² 0.5.1 is a Beta.** The native GPUI + Rust desktop app now replaces Electron on Windows, macOS and Linux. It is usable day to day but still has rough edges and known issues. Back up your data before updating, and report problems on [GitHub Issues](https://github.com/collection-of-things/emc2/issues).

### Upgrading

- **Windows x64:** v0.4.0 offers this update in the app. Installing it, or running `Emc2-0.5.1-win-x64.exe`, replaces the Electron app in place and keeps your existing profile, accounts and mail.
- **macOS:** Requires macOS 15 or later. Download the DMG for Apple silicon (`arm64`) or Intel (`x64`) manually; the app does not update itself to this version. The GPUI app starts with its own profile folder (`~/Library/Application Support/Emc2 GPUI`), so add your accounts again.
- **Linux x64:** Download the AppImage manually; the app does not update itself to this version. The GPUI app starts with its own profile folder (`~/.local/share/emc2-gpui`), so add your accounts again.

### Added

- Add a "Receive nightly updates" toggle and update-check control to Settings → About and storage in the GPUI desktop app so stable installs can opt in to nightly releases and switch back to stable without downgrading.
- The GPUI app now has a Settings button and `Ctrl+,`/`Cmd+,` shortcut opening native Settings, plus Needs attention and Waiting views, sidebar counts, foldable sidebar groups, an account card and a sidebar toggle (`[`).
- The GPUI desktop app opens Today, Calendar, Projects, Agent review and Contacts as native views backed by the local mail service.

### Changed

- Show the GPUI mail row selection checkbox only on hover (or when selected) in place of the sender avatar instead of in a permanent column beside it.
- Bring the native inbox closer to Gmail and Apple Mail with compact rows, sender logos and unread dots, hover actions, provider icons and neutral light/dark surfaces.
- Manual nightly workflow dispatches now bypass the six-hour cooldown while still requiring new commits on `main` past the last nightly tag.

### Fixed

- The GPUI mail list cleans bot and Markdown previews and ellipsizes long rows, account rows filter the list (`0` to `9`), the reader shows call-to-action buttons, attachments and a light-paper mode, and Add account uses production copy with styled actions.
- Remove blue pointer-focus halos and shortcut badge borders, use the floating composer for replies, keep Add account visible, soften sidebar selection over native transparency, distinguish Calendar selection from today, and round the outer Windows shell and compact concentric mail pane without a full-window rounded shader.

### Documentation

- Install, storage, security and contributor guides now describe the native GPUI app and Rust mail service that replaced Electron. ([#388](https://github.com/collection-of-things/emc2/pull/388))

## 0.5.0 - 2026-12-08

### Beta

- **Emc² 0.5.0 is a Beta.** The native GPUI + Rust desktop app now replaces Electron on Windows, macOS and Linux. It is usable day to day but still has rough edges and known issues. Back up your data before updating, and report problems on [GitHub Issues](https://github.com/collection-of-things/emc2/issues).

### Upgrading

- **Windows x64:** v0.4.0 offers this update in the app. Installing it, or running `Emc2-0.5.0-win-x64.exe`, replaces the Electron app in place and keeps your existing profile, accounts and mail.
- **macOS:** Requires macOS 15 or later. Download the DMG for Apple silicon (`arm64`) or Intel (`x64`) manually; the app does not update itself to this version. The GPUI app starts with its own profile folder (`~/Library/Application Support/Emc2 GPUI`), so add your accounts again.
- **Linux x64:** Download the AppImage manually; the app does not update itself to this version. The GPUI app starts with its own profile folder (`~/.local/share/emc2-gpui`), so add your accounts again.

### Added

- macOS now ships the native GPUI desktop app and its bundled Rust mail service for Apple silicon and Intel.
- Windows x64 releases now ship the native GPUI + Rust desktop installer (`Emc2-<version>-win-x64.exe`) in place of Electron.

### Changed

- Linux x64 releases now ship the native GPUI AppImage with the bundled Rust mail service instead of Electron.

### Fixed

- The Windows installer restores the Emc² Start search shortcut and replaces the previous Electron installation without removing the mail profile. Emc² opens even if Windows cannot register the tray icon, and cached mail previews with unpaired UTF-16 no longer prevent the inbox from loading.
- The Linux app shows the Emc² icon in its window title bar and taskbar on X11.

## 0.4.0 - 2026-12-08

### Highlights

- **Rust mail service.** The standard Electron desktop installers now run the mail service rewritten in Rust with [Laravel for Rust](https://laravel.com/rust/docs) by default. To switch back to the bundled Node service with the same profile, set `EMC2_MAIL_SERVICE=node` before launching Electron. The browser-hosted app still uses Node. Microsoft Graph accounts, IMAP folder browsing and phone-access management are not available in the Rust service.
- **Native GPUI desktop rewrite (Windows preview).** Try the native inbox, reader and composer from source on Windows x64 using the [GPUI preview instructions](https://github.com/collection-of-things/emc2/tree/v0.4.0/desktop/gpui-prototype#opt-in-preview). The preview is opt-in, starts with synthetic mail by default, and still runs the Node mail service. Electron remains the default desktop app.

### Before updating

- To back up local workspace records and draft attachments, open **Settings → About and storage → Encrypted workspace backup**, enter and confirm a passphrase of at least 12 characters, and choose **Export encrypted backup**. Keep the file and passphrase separately. The export is not a full profile or mailbox backup. See the [backup guide](https://github.com/collection-of-things/emc2/blob/v0.3.0/docs/storage-and-backups.md#encrypted-workspace-backups).

### Added

- The Rust mail service reads desktop bootstrap status from an existing encrypted profile and returns a draft count and change token from the same database snapshot. The GPUI preview still uses Node. ([#360](https://github.com/collection-of-things/emc2/pull/360))
- The Rust mail service serves desktop mailbox metadata through `/api/state` without changing the encrypted profile. ([#362](https://github.com/collection-of-things/emc2/pull/362))
- The Rust mail service opens locally stored messages and returns the desktop CSRF token. ([#364](https://github.com/collection-of-things/emc2/pull/364))
- The Rust mail service saves Inbox autopilot settings in the existing encrypted profile. ([#365](https://github.com/collection-of-things/emc2/pull/365))
- The Rust mail service lists and reopens encrypted local drafts without altering them. ([#366](https://github.com/collection-of-things/emc2/pull/366))
- The Rust mail service saves and deletes local drafts, undoes local mail actions, and holds durable outbox entries for review. ([#368](https://github.com/collection-of-things/emc2/pull/368))
- The Rust mail service syncs IMAP Inbox mail, applies remote mail actions, and sends queued mail over TLS SMTP. ([#369](https://github.com/collection-of-things/emc2/pull/369))
- The Rust mail service supports Google sign-in, syncs Gmail Inbox mail, updates it remotely, and submits queued messages through the Gmail API. ([#370](https://github.com/collection-of-things/emc2/pull/370))
- The Rust mail service supports local search and saved views, Gmail and IMAP archive search, on-demand Gmail conversation expansion and bounded Sent imports, account renaming and removal, IMAP account setup, contacts, sender logos, work sessions, and encrypted-store compaction. It downloads cached attachments, stores draft uploads, recovers message formatting and missing attachments, proxies referenced images, and supports forwarding, batch actions and reviewed unsubscribe. It serves Electron without phone-access management, supports local assistant grants, provider settings without exposing keys, Teach previews and saves, and reviewed reply drafts without automatic sending; new unread mail is eligible even when Teach classified it, unless already Handled. It supports commitment and project edits, project decisions, cross-backend version 1 encrypted backups, and restores pin, snooze and handled flags when mail is first cached. Calendar features include working hours, saved offers, availability and reviewed bookings, local calendar events, Google Calendar sync, and reviewed invitations, cancellations and RSVPs with reconciliation instead of automatic retries. ([#371](https://github.com/collection-of-things/emc2/pull/371))
- The Rust mail service publishes new-mail and Google sign-in events to Electron, refreshes the Drafts badge after draft and Outbox changes, and supports local MCP discovery and scoped tools. MCP is off by default; replies remain drafts until explicitly sent. ([#372](https://github.com/collection-of-things/emc2/pull/372))
- Needs attention opens first with unread, important and pinned Primary mail. Use Mark handled to clear a resolved email and Return to inbox to restore it.
- Move an email to another Inbox tab from its action menu. You can also route future mail from that sender in the same account.
- Create Auto Labels from mail filters or plain-language AI rules. Preview matches before saving, filter mail by the label and optionally send matches to an Inbox tab.
- The mail reader blocks likely tracking pixels while displaying ordinary images. You can show blocked images for the current message when images are enabled and Privacy is off.
- Set new-mail notifications per account to All mail, Needs attention or Off, with time-zone-aware quiet hours and exceptions for specific senders and conversations. Pick conversations from cached search results; Escape dismisses the picker before closing Settings.
- Search finds mail by attachment with `has:attachment` and `filename:`, using attachment names already on the device without downloading files. Search older mail sends both to Gmail, applies them after import for IMAP, and its result line now names the dates the examined matches span.
- Encrypted workspace backups include Auto Labels and one-message tab corrections. The import preview shows what can be restored and what will be skipped without changing existing inbox choices.
- IMAP accounts can browse their provider folders, including nested folders, pin favorites under the account in the sidebar and move an email to another folder of the same account. Folder roles come only from the server's declared special-use flags, browsing is bounded to the newest 50 emails and says when results are empty or incomplete, a move back to Inbox keeps the email's pin, snooze and Handled state, and a move that the server does not confirm leaves the cached email unchanged and says so.
- Desktop Settings can pair a phone with the current inbox and saved drafts over private Tailscale HTTPS. Access is off by default; paired passkeys remain trusted after restart, and Settings can revoke them.
- Native Outlook and Microsoft 365 account support through Microsoft delegated OAuth (PKCE S256) and Microsoft Graph mail operations (inbox sync with pagination and partial-failure preservation, read/unread state, batch read-state updates, archive/inbox/trash moves, sent mail, search, attachment download, and send with existing outbox duplicate protection). Tokens are stored in the existing encrypted account store, and cancellation, reconnect, revocation, and tenant/consent restrictions surface clear, credential-safe errors.
- Set a no-reply reminder in Compose or Sent. Waiting shows when to follow up and which synced reply cleared a reminder, without sending anything automatically. Set a default time and optionally skip weekends. [#325](https://github.com/collection-of-things/emc2/issues/325)
- Import older Sent and Archive mail from Settings → Accounts, or open History import from Sent and All cached. See progress, stop, and resume per account without changing mail at your provider. Running imports pick up after the app restarts. ([#337](https://github.com/collection-of-things/emc2/issues/337))
- Inbox settings let you choose Inbox, Today or a saved view at startup, pin and reorder saved views in the sidebar, and keep selected accounts out of the unified inbox without hiding them individually.
- See why an email landed in its Inbox tab, including when expanded in a conversation, correct just that email, or explicitly teach a rule for future mail. Auto Labels support pause, account-specific priority, exceptions, and previewed changes to cached mail with local undo.

### Changed

- Electron starts the Rust mail service by default. Set `EMC2_MAIL_SERVICE=node` before launch to use the bundled Node service with the same profile. Electron waits for Rust to bind before authenticating, keeps connectivity updates flowing while the OpenCode replacement prompt is open, and holds pending mail for review at quit. Electron can still quit if the service stops. On 0.3.0 the pre-switch backup reminder appears only with Node. ([#373](https://github.com/collection-of-things/emc2/pull/373))
- Release and nightly installers build the Rust mail service with the same pinned Rust version on Linux, macOS, and Windows. ([#374](https://github.com/collection-of-things/emc2/pull/374))
- The desktop inbox chrome is calmer and more Zen-like: the sidebar and slim 38px toolbar sit on one continuous outer mat around a crisper embedded viewport, search is a quieter centered pill, sidebar selection uses a restrained accent tint, Inbox category icons are monochrome with accent reserved for the active tab, mail-row checkboxes stay hidden until hover, focus or bulk selection, hover and selection paint as inset rounded row pills without changing virtual row heights, and previews strip raw HTML-comment and markdown noise. The bottom account summary no longer repeats the separate All accounts filter. ([#307](https://github.com/collection-of-things/emc2/pull/307))
- Nightlies now publish versioned prereleases from `main`. Desktop users can opt in under **Settings → About and storage**; stable installations never receive nightly offers unless opted in. ([#332](https://github.com/collection-of-things/emc2/pull/332))
- The opt-in GPUI preview adopts quieter, borderless reader tools, compact Reply and Forward buttons, neutral selections and two-line mail cards, keeping the message—not button outlines—at the center of the interface.
- The GPUI preview makes the inbox easier to scan with a unified selection toolbar, distinct unread and selected rows, and a measured reading pane with compact inline reply actions.
- Matched the GPUI reader actions to the toolbar with quiet icons, neutral hover states, focus rings, and tooltips.
- Katagami Sans gives the interface the same typography on Windows, macOS and Linux. ([#340](https://github.com/collection-of-things/emc2/pull/340))
- The opt-in GPUI preview adopts Lumen light and dark appearances, bundled Host Grotesk and Geist Mono, a warmer inset shell, spacious avatar-free mail rows and soft controls. Only the inset mail pane has tighter 12px corners and an evenly inset category rail with concentric corners; buttons, search and dialogs keep their original Lumen geometry. The expanded From menu aligns with compose fields and leaves room for keyboard focus; inline Reply reveals its bottom edge after loading. The message editor matches the reader's body typography and uses a neutral blinking caret with a quiet focus border instead of a bright outer halo, respecting Windows' no-blink preference; other controls retain their typography, caret and focus indicators. A sun/moon header control switches appearance for the current session; Electron remains the default app. ([#341](https://github.com/collection-of-things/emc2/pull/341))
- The opt-in GPUI preview centres header search on the window, uses brand Mass ink for the light lockup and headings, shows the reader date as quiet body text, and removes the line under mail-list date headings, and simplifies the sidebar with brand labels, account dots, hidden zero counts and a one-line sync status. The header is 8px shorter, giving the mail list and reader more height, with its row centred between the window top and the mail pane, and on Windows the frame around the mail pane is translucent over an acrylic blur unless Transparency effects is off. The composer and other controls are unchanged. ([#342](https://github.com/collection-of-things/emc2/pull/342))
- Adding an email account starts with its address. Known domains open the matching sign-in or app-password setup; other addresses carry over to the provider chooser and manual IMAP/SMTP setup. Paired phones use the chooser for Outlook addresses; it shows desktop-only guidance instead of offering Microsoft OAuth. Privacy mode validates the address without revealing it. [#336](https://github.com/collection-of-things/emc2/issues/336)
- Search older mail from cached search results, even when nothing matches locally. Pick one account and see the provider scope and match limit without opening search help. ([#337](https://github.com/collection-of-things/emc2/issues/337))

### Fixed

- History import reports messages skipped for size separately from cached mail and shows when an import completes with omissions.
- Imported IMAP Archive mail can be moved to Trash when its saved mailbox identity is still valid.
- Inbox placement names the Teach rule when it lets a known correspondent’s email sort by type instead of staying in Primary.
- When the desktop app catches up on mail, it shows newly fetched rows together once each account finishes fetching, without waiting for AI sorting. Existing cached mail stays visible and the first import into an empty cache still shows progress. ([#361](https://github.com/collection-of-things/emc2/pull/361))

### Documentation

- [ADR 0160](https://github.com/collection-of-things/emc2/blob/v0.4.0/docs/adr/0160-offline-scheduled-delivery.md) proposes how Send Later could work with the Emc² host offline and compares provider scheduling with a hosted sender. Send Later still requires the host to be running and online. ([#331](https://github.com/collection-of-things/emc2/issues/331))
- Propose which inbox settings and local triage state could sync across devices, including offline edits and revocation ([ADR 0209](https://github.com/collection-of-things/emc2/blob/v0.4.0/docs/adr/0209-cross-device-inbox-settings.md), [#330](https://github.com/collection-of-things/emc2/issues/330)). Sync is not implemented.

## 0.3.1 - 2026-12-07

### Added

- Added an opt-in Windows GPUI preview that opens an isolated synthetic inbox through the existing mail service. The default Electron app and saved profiles are unchanged.
- The Windows GPUI preview now reads formatted mail with native headings, lists, tables and validated browser links. Its Privacy and Images controls let you hide personal information and choose whether to load remote images.
- The synthetic Windows GPUI preview now supports marking mail read or unread, Done (archive), returning archived mail to Inbox, local snooze with Undo, and Trash with confirmation.
- The synthetic Windows GPUI preview can save and reopen encrypted plain-text drafts, queue sends, and show delivery status and Sent-copy warnings in the Outbox. The composer supports Windows IME, click-to-position, and keyboard selection without splitting accents or emoji.
- The native Graphite preview adds icon navigation and Privacy/Image controls, full-width date-grouped mail, reader metadata and icon actions, a floating composer, and a keyboard-accessible Trash confirmation.
- The opt-in Windows preview adds cached-mail search and filters, bulk mail actions, reader navigation and pin/reply/forward controls, and composer controls for Cc/Bcc, formatting, attachments, undo delay and scheduled sends.
- The Windows GPUI preview can set up synthetic IMAP/SMTP and Google accounts and shows which accounts are syncing.
- The Windows GPUI preview can optionally use an existing Electron-encrypted profile when Electron is closed. The default launch still uses synthetic mail.
- The opt-in Windows GPUI preview now runs mail sync in the notification area. Close the window to free frontend memory; reopen it from the tray, or choose Quit to finish active mail work and shut down.
- Closing the Windows GPUI preview or quitting from the tray now asks before discarding unsaved draft edits.
- Fixed a Windows GPUI debug-build crash when rendering the inbox toolbar after opening from the tray.

### Changed

- The GPUI preview makes the inbox easier to scan with a unified selection toolbar, distinct unread and selected rows, and a cleaner reading pane with a one-click inline reply prompt.
- The Windows GPUI preview puts minimize, maximize/restore, and close in the app header instead of a separate title bar.
- The GPUI preview matches the Zen-style desktop shell with a shared sidebar and header frame around an inset mail viewport.
- Refined the GPUI preview toolbar and sidebar logo, increased control contrast, and kept mail sync in the sidebar footer.
- Matched the GPUI reader actions to the toolbar with high-contrast outlines, rounded hover states, focus rings, and tooltips.

- The GPUI preview opens Commands with Ctrl+K, replies inline with an expand-to-window option, and offers local Send later scheduling and an undo-delay dropdown. Compose adds attachment limits and summary, grouped formatting icons, and window controls.
- Contributors add separate changelog notes per pull request, so merging one stack no longer conflicts with another stack's release notes. The release owner collects those notes into the versioned changelog.

### Fixed

- Fixed a GPUI debug-build crash when displaying the composer and its Send button.
- GPUI compose now shows quote bars and list markers while editing and after reopening a draft. Inline replies fit the reader pane.

- Commands in the GPUI preview lets typed text reach its search field, and the undo-delay dropdown includes 30 seconds.

- The GPUI preview refreshes active searches when cached mail changes, quotes formatted mail, and no longer carries discard confirmation between drafts. Successive formatting preserves earlier styles, and synthetic scheduled sends dispatch when due. Undo send returns a queued message to Drafts before submission.
- The GPUI composer keeps styles through text edits and draft reopen, and adjacent quotes save with a single line break.
- The GPUI composer preserves blank lines around quotes and lists and updates link destinations when the URL text changes.
- Pasting text that ends with a newline over the last list item in the GPUI composer no longer adds an empty item.
- GPUI mail shortcuts now follow the same availability rules as the toolbar, including for archived messages in All cached.
- GPUI Drafts now shows saved drafts and Outbox entries across all accounts, labelled by account.

- In the Windows GPUI preview, clicking an Inbox category, Snoozed, or Done returns keyboard focus to the message list.
- Opening a message in the full-width GPUI list keeps its row visible when the reader opens beside it.
- Switching fields during IME composition in the Windows GPUI preview no longer leaves Save draft and Queue send disabled.
- The Windows GPUI preview keeps Japanese IME marks on field changes and no longer waits for a new composition before accepting input in the next field.
- Leaving a compose field drops a pending standalone dead-key accent without clearing the Windows keyboard state.
- The Windows GPUI composer discards late IME updates from the field that just lost focus, so they cannot enter the next field.
- The Windows GPUI preview handles the Japanese IME-On key without changing the Kanji key or compose blur behavior.

## 0.3.0 - 2026-12-07

### Before the Rust update

- The next Emc² update is planned to move to Rust. Before installing it, go to **Settings → About and storage → Encrypted workspace backup** in the desktop app. Enter and confirm a passphrase of at least 12 characters, choose **Export encrypted backup**, and keep the file and passphrase separately. This saves local workspace records and draft attachments, not your mailbox, calendar, account credentials, or full app profile. See the [backup guide](https://github.com/collection-of-things/emc2/blob/v0.3.0/docs/storage-and-backups.md#encrypted-workspace-backups).
- The 0.3.0 desktop app shows a dismissible reminder with a shortcut to the backup settings. Closing Settings returns keyboard focus to that shortcut.

### Added

- Inbox autopilot can automatically mark new lowest-relevance newsletters and promotions handled, with optional Social, Transactions and Updates categories. It is off by default, skips the first mailbox import, protects Primary, important, pinned, security, ruled and correspondent mail, and leaves provider read/archive state unchanged so mail can return from Handled. ([#303](https://github.com/collection-of-things/emc2/pull/303))

### Changed

- New mail and action notifications are compact individual command cards: the newest three stay visible, additional non-error notices collect in a stacked overflow control that expands back into separate cards, and errors remain visible. Working empty states center in their pane, coverage details move behind a `?` control beside a persistent footer, and ordinary controls use one neutral color and divider grammar. ([#305](https://github.com/collection-of-things/emc2/pull/305))
- The landing page names GitHub as the single source repository: the header, footer, download note and FAQ no longer mention or link git.cafe. ([#310](https://github.com/collection-of-things/emc2/pull/310))

### Fixed

- Body search results no longer vanish while opening or refreshing mail revalidates their changed content version. ([#309](https://github.com/collection-of-things/emc2/pull/309))
- With Subtle or Glass reduced to an opaque material on Windows, the Workspace, Mail and Accounts heading covers match the window frame instead of showing white strips. ([#302](https://github.com/collection-of-things/emc2/pull/302))
- Opened mail now has a Back control at the leading edge of its toolbar. The select-all control and Today status counts align with their rows, and Today's empty reading pane no longer appears as a mismatched side strip. ([#302](https://github.com/collection-of-things/emc2/pull/302))

### Documentation

- Added a Windows GPUI inbox experiment and documented how to repeat its memory comparison with Electron.

## 0.2.45 - 2026-11-30

### Changed

- Mail rows are quieter: unread mail is marked by weight and ink instead of a tinted bed, row hairlines are gone, dates are never bold and subjects share one left edge in full-width rows. Beside an open message, list rows are two lines: sender, account and date, then subject with a trailing preview. The reader toolbar keeps Archive, Handled, Trash, Snooze and Reply visible and moves the other actions into a More email actions menu, with Previous, Next and Close at the right; shortcuts are unchanged. The reader keeps subject, sender and body in one centered 620px column with compact reply buttons, and Settings uses one heading, card and row grammar with a neutral section rail and a carded shortcut editor. ([#299](https://github.com/collection-of-things/emc2/pull/299))
- Handled stays visible before first use and explains its empty state; workspace, contacts, assistant and settings empty states now share one clearer treatment. ([#298](https://github.com/collection-of-things/emc2/pull/298))
- Inter Variable is bundled as the interface typeface across macOS, Windows and Linux, with platform UI fonts as fallbacks. ([#298](https://github.com/collection-of-things/emc2/pull/298))
- Settings sections are grouped more clearly, include visible descriptions and can be filtered from the section rail. ([#298](https://github.com/collection-of-things/emc2/pull/298))
- Settings uses a larger floating window, ordinary interface controls use neutral symmetric corners while the brand mark shape stays scoped to Compose, Send and sidebar selection; the desktop composer is a larger floating panel resizable from every edge and corner. The inset working viewport now follows platform window-corner conventions with a restrained application-panel cap instead of one fixed radius. ([#298](https://github.com/collection-of-things/emc2/pull/298))
- The main toolbar centers a bounded search field with search and Commands shortcuts inside it, uses compact evenly spaced controls, and gives sidebar selection a quiet accent tint. ([#298](https://github.com/collection-of-things/emc2/pull/298))
- Mail browsing uses the full viewport until a message opens; empty mail states center in the pane, row selection aligns with Select all, selection actions stay in the existing summary rail, and Inbox category names remain readable whenever the rail has room. ([#298](https://github.com/collection-of-things/emc2/pull/298))

### Fixed

- The Workspace, Mail and Accounts section headings no longer sit on a raised bar; their scroll cover matches the window frame in opaque windows and stays transparent under macOS materials. ([#297](https://github.com/collection-of-things/emc2/pull/297))

## 0.2.44 - 2026-11-28

### Added

- Nightly builds: a daily prerelease named `nightly` with Windows, macOS (Apple silicon) and Linux installers built from the `nightly` branch. Stable installs never update to it. ([#294](https://github.com/collection-of-things/emc2/pull/294))

### Changed

- The mail list and reader have a cleaner Gmail-style layout, with clearer unread state, in-row actions, a more readable message header and reply controls. New messages use a compact docked composer; replies open inline and can pop out, while phones keep the full-screen composer. ([#289](https://github.com/collection-of-things/emc2/pull/289))
- The sidebar and toolbar sit on the window frame, and mail and work views share one rounded viewport inset from the window edge; the docked composer rests on its bottom edge. Appearance can set the viewport flush against the right and bottom window edges. ([#293](https://github.com/collection-of-things/emc2/pull/293))

### Fixed

- A pinned date heading no longer highlights, shows actions for or opens the email hidden beneath it. ([#289](https://github.com/collection-of-things/emc2/pull/289))
- Marking a large selection read or unread no longer locks the app. Changes are sent to each account's provider in one request, and unrelated mail actions no longer appear to be waiting for sync. ([#290](https://github.com/collection-of-things/emc2/pull/290))

## 0.2.43 - 2026-11-25

### Added

- Mark handled takes an email out of the Inbox in Emc² only; the provider mailbox is unchanged. Handled mail is listed in the Handled view, shows who handled it and why, and Undo or Return to inbox brings it back. A new reply arrives in the Inbox as usual. ([#275](https://github.com/collection-of-things/emc2/pull/275), [#285](https://github.com/collection-of-things/emc2/pull/285))
- People you have written to stay in Primary even when their mail looks like a newsletter or promotion. Only your own Teach rule can move them. ([#275](https://github.com/collection-of-things/emc2/pull/275))
- Assistants can be granted two new permissions: Mark email handled (for example, a CI failure they already fixed) and Route senders to Inbox tabs. Both apply immediately without review, stay within the assistant's accounts, cannot demote people you have written to and cannot change your Teach rules. An assistant can change or remove only its own rules and return to the Inbox only mail it marked handled itself, and archived mail cannot be marked handled. Rules an assistant set are labelled in Settings, where you can delete them. ([#275](https://github.com/collection-of-things/emc2/pull/275), [#285](https://github.com/collection-of-things/emc2/pull/285))
- Fastmail and Yahoo show their real marks, and custom IMAP accounts with Outlook, Proton, Zoho, AOL, GMX, Yandex, Tuta, mailbox.org, HEY or Posteo addresses show that provider's mark. ([#287](https://github.com/collection-of-things/emc2/pull/287))
- Sender logos can come from the domain's own BIMI record when the brand library has no entry. ([#287](https://github.com/collection-of-things/emc2/pull/287))

### Changed

- The sidebar lists Workspace above Mail, then Accounts, with quieter section labels, tighter rows, a rounded account marker and an icon for All accounts; the Drafts icon matches the other icons. On macOS 26 the app name no longer crowds the larger window buttons. ([#276](https://github.com/collection-of-things/emc2/pull/276), [#287](https://github.com/collection-of-things/emc2/pull/287))
- Provider marks show their brand colors again, sender avatars and signature controls take the brand's asymmetric corner shape, each Inbox category tints its tab icon, and sorting reasons read as quiet chips. ([#287](https://github.com/collection-of-things/emc2/pull/287))
- Mail row dividers run the full width of the list, and date headings close with a heavier rule. ([#287](https://github.com/collection-of-things/emc2/pull/287))
- Drafts account tabs match the Inbox tabs and show each account's mark, and draft account labels sit under the recipient. ([#287](https://github.com/collection-of-things/emc2/pull/287))

### Fixed

- With Glass on macOS, mail rows, date captions and sidebar section labels no longer sit on darker or lighter bands in every theme, and Reduce transparency now gives an opaque window. ([#276](https://github.com/collection-of-things/emc2/pull/276))
- Disabled sidebar rows are no longer dimmed twice, and with Glass and Reduce transparency the sidebar section labels stay pinned while their rows scroll. ([#284](https://github.com/collection-of-things/emc2/pull/284))
- Opening and closing a new message no longer leaves a signature-only draft. ([#287](https://github.com/collection-of-things/emc2/pull/287))
- Mail row dividers stay visible while another row is hovered. ([#287](https://github.com/collection-of-things/emc2/pull/287))

## 0.2.42 - 2026-11-22

### Changed

- The mailbox puts Drafts next to Inbox and gives search, Compose, and the sidebar toggle clearer positions. The list distinguishes unread mail, the keyboard cursor, bulk selection, and the message open beside it. The reader, composer, work views, and Settings use clearer headings and consistent selection styles. ([#273](https://github.com/collection-of-things/emc2/pull/273))
- On phones, search and Commands share a row and the Inbox category picker keeps its full touch area. ([#273](https://github.com/collection-of-things/emc2/pull/273))
- New installs open on a neutral dark Graphite theme with a blue accent, app text uses the system font, compact mail rows grow to 28px and email bodies read at 15px with roomier spacing. Sender text that is too low-contrast to read is now recolored at the stricter small-text minimum. In dark mode, the email toolbar can draw the open message body on a light background, and the compose editor writes on the same light surface. The Mass theme stays available in Settings, Appearance, and existing choices are untouched. ([#272](https://github.com/collection-of-things/emc2/pull/272))

### Documentation

- Point the README and marketing website metadata to [the Cloudflare-hosted website](https://emc2.collection-of-devs.workers.dev/). ([#270](https://github.com/collection-of-things/emc2/pull/270))

## 0.2.41 - 2026-11-22

### Changed

- Images in email now load by default. A new image button beside the Privacy eye in the toolbar hides them in every email and remembers your choice, replacing the "Show images" strip above each message. ([#261](https://github.com/collection-of-things/emc2/pull/261)) While personal information is hidden, images start hidden and the same button shows them until you hide personal information again.
- The mail list runs edge to edge: the selected and hovered email fill the whole row with no gaps at the pane edges, the selection checkbox appears over the avatar when you point at a row, sender names line up with their subjects, and unread dots sit on the avatar in every layout. ([#261](https://github.com/collection-of-things/emc2/pull/261))
- Date groups, sidebar headings and counts use plain sentence-case text instead of spaced-out capitals, dividers are single lines, and sidebar icons stay quiet until selected, so the window reads calmer. ([#261](https://github.com/collection-of-things/emc2/pull/261))
- Update the desktop runtime to Electron 45 and refresh mail-provider libraries and build dependencies. ([#262](https://github.com/collection-of-things/emc2/pull/262), [#263](https://github.com/collection-of-things/emc2/pull/263), [#264](https://github.com/collection-of-things/emc2/pull/264), [#265](https://github.com/collection-of-things/emc2/pull/265), [#266](https://github.com/collection-of-things/emc2/pull/266), [#267](https://github.com/collection-of-things/emc2/pull/267), [#268](https://github.com/collection-of-things/emc2/pull/268))

### Fixed

- Recover oversized IMAP message metadata when its date is invalid, and report a missing attachment part without leaving its connection open. ([#264](https://github.com/collection-of-things/emc2/pull/264))

- With images hidden, emails keep their layout: a hidden logo keeps its own line instead of pulling the next text beside an empty box, and tracking pixels no longer leave grey specks. ([#261](https://github.com/collection-of-things/emc2/pull/261))

- Correct the corrupted small macOS app icon used in system dialogs and add Retina icon representations. Existing installations need a rebuilt app to receive the corrected artwork. ([#219](https://github.com/collection-of-things/emc2/issues/219))

## 0.2.39 - 2026-11-14

### Added

- Choose OpenRouter, Groq, Mistral or xAI when adding an assistant API key, alongside OpenAI, Anthropic and DeepSeek. Other OpenAI-compatible providers still accept a custom HTTPS endpoint and model. Setup explains that API billing is separate from chat subscriptions. ([#253](https://github.com/collection-of-things/emc2/issues/253))

### Fixed

- Fetch Sent can import recent mail from IMAP Sent folders recognized by the mail library when the server omits its Sent flag. Imports open the folder read-only and retain cached mail on failure. ([#252](https://github.com/collection-of-things/emc2/issues/252))

## 0.2.38 - 2026-11-11

### Fixed

- Scheduled-send notices now clear after successful sending, while warnings and messages needing attention remain visible. Sent receipts stay available in Scheduled. ([#249](https://github.com/collection-of-things/emc2/issues/249))
- Fetch Sent now refreshes each connected account from the combined Sent view, so recent messages can be imported without switching accounts. ([#247](https://github.com/collection-of-things/emc2/issues/247))

## 0.2.37 - 2026-11-09

### Changed

- Mail sorting no longer uses OpenAI. The OpenAI key field is gone from Settings, and a key saved by an older version is erased at startup. Local sorting and Jev sorting work as before. Agent providers you set up yourself are not affected. ([#246](https://github.com/collection-of-things/emc2/pull/246))

## 0.2.36 - 2026-11-08

### Changed

- Newsletters wider than the reader shrink to fit, down to half size. Mail that remains too wide at that limit can still scroll sideways without a visible scrollbar. ([#240](https://github.com/collection-of-things/emc2/pull/240))
- Hidden-image placeholders use a neutral grey box with a hairline outline that stays visible on light and dark sender backgrounds. ([#240](https://github.com/collection-of-things/emc2/pull/240))

### Fixed

- Prevent conflicting actions on a message while its read request is pending, while keeping unrelated mail usable. ([#239](https://github.com/collection-of-things/emc2/pull/239))
- Keep dismissed bulk action results hidden when a later mail refresh fails, including after navigation; report the refresh failure in a notification.

- Keep Drafts, compose editing and saving, Contacts, Settings and unrelated mail available while bulk or single-message actions finish. Only conflicting message actions and affected account operations wait. ([#238](https://github.com/collection-of-things/emc2/issues/238))
- Keep independent settings and accounts usable during Sent imports and settings requests. Account connection checks can continue after closing their dialog, with later errors reported in notifications. ([#238](https://github.com/collection-of-things/emc2/issues/238))
- Reduce repeated background-color processing when rendering deeply nested formatted mail. ([#238](https://github.com/collection-of-things/emc2/issues/238))

- Cloudflare website previews build the static page before uploading it and include the required preview configuration. ([#240](https://github.com/collection-of-things/emc2/pull/240))
- Mail with sender styles no longer shows its own scrollbar while images are hidden, and the reader scrolls with the pointer over the message. Styled mail now renders in the reader itself with sender rules scoped to the message ([#240](https://github.com/collection-of-things/emc2/pull/240), [ADR 0130](https://github.com/collection-of-things/emc2/blob/v0.2.36/docs/adr/0130-scoped-sender-styles-in-reader.md)).
- Hidden-image placeholders narrow with the reader the same way their images do, so showing images no longer changes the layout width. ([#240](https://github.com/collection-of-things/emc2/pull/240))

## 0.2.35 - 2026-11-07

### Added

- One Start agent button prepares replies for unread inbox mail now with the saved provider key and turns on automatic replies for new mail. It is on the Agent review page and on each assistant card; a running card shows Scan now. Replies go to Review; nothing is sent.
- Anthropic (Claude API) is a provider choice under Bring your own key.
- Approving replies the app prepared with a provider key no longer needs MCP enabled, including replies prepared before this version.

### Removed

- The Claude Code (signed in) provider added in 0.2.33. Saved Claude Code settings are removed and automatic replies for those assistants are turned off; save a provider API key instead.

## 0.2.32 - 2026-11-07

### Fixed

- Opening a message in the side-by-side reader keeps the list's selection checkboxes and current selection. Select all inside the reader still selects message text. ([#232](https://github.com/collection-of-things/emc2/issues/232))
- Rejected assistant access saves show the server error and keep the editor usable instead of requiring unknown-outcome recovery. Settings remains closable after failed or uncertain saves. ([#234](https://github.com/collection-of-things/emc2/issues/234))

## 0.2.31 - 2026-11-06

### Fixed

- Formatted mail now accounts for translucent reader backgrounds when choosing readable text colors, including dark themes. ([#223](https://github.com/collection-of-things/emc2/issues/223))

<!-- /coderabbit-ai-generated:v1 -->

<!-- coderabbit-ai-generated:v1 -->

<!-- coderabbit-ai-generated-section:v1:4b7469c3f8b60f3dfe3e5396aa98d6ec88fb17e764b7e74b3d0529899fc3b17d -->

- Sidebar section headings now pin beneath the brand header, and account status markers stay on their account rows with full status in their tooltips. The footer reports connections needing attention and announces status updates politely. In the phone drawer, account status buttons have wider touch targets. ([#225](https://github.com/collection-of-things/emc2/issues/225))

<!-- /coderabbit-ai-generated:v1 -->

- With mail open beside the list, Inbox categories stay on one row across the full rail instead of stacking into two rows inside the list column, so the reader keeps its space and the toolbar's view title lines up with the rows below it. When the named tabs cannot fit — a larger text scale or a narrow side-by-side window — inactive categories return to icon and count instead of wrapping, clipping or scrolling. ([#221](https://github.com/collection-of-things/emc2/issues/221))
- Mail list cards stop reserving a wide empty gutter and stop parking markers in it: the unread accent dot now badges the sender avatar's lower-right corner with a ring that follows the row's hover and selected fills, the account color dot sits centered before the account name on the metadata line, the selection gutter shrinks to the checkbox column plus a consistent gap, and narrow list columns beside the reader take the compact 24px avatar so sender names keep their room. ([#222](https://github.com/collection-of-things/emc2/issues/222))
- Newsletters no longer open with an empty band: the invisible padding senders pack after preview text collapses to one space, hidden preview text now shows as a single readable line, and any sender text written in its own background's color is re-inked to a readable dark or light. ([#223](https://github.com/collection-of-things/emc2/issues/223))
- After Show images, spacer and divider images keep the size the sender gave them instead of stretching to their natural size, so the message text no longer disappears below a large empty block. ([#224](https://github.com/collection-of-things/emc2/issues/224))

## 0.2.30 - 2026-11-06

### Added

- Assistants with a provider key now prepare reply proposals for new mail by themselves. With the switch on, the subject, sender, recipient and plain text of matching new mail go to the selected provider without a click. A switch on each assistant card turns this on or off, with options for Important only or all new mail, an instruction and a daily limit. Saving a key for the first time turns it on. Proposals still wait in the Review queue, and nothing is sent. ([#213](https://github.com/collection-of-things/emc2/pull/213))
- Emc² now tells you when a scheduled email missed its send time because the app was closed, asleep or offline. One alert gives the count and stays until you dismiss it or resolve the messages, with a matching desktop notification when those are on. Scheduled marks each one Missed with its original time. Neither alert shows a subject, address or body, and missed mail still waits for Send now, Edit, Reschedule or Discard. ([#217](https://github.com/collection-of-things/emc2/pull/217))

### Changed

- Apply the Emc² brand palette, type and shapes across the interface: the default theme becomes Mass (dark) and Lumen (light) surfaces with an Energy accent and pinned brand primary fill; Host Grotesk replaces the system UI font with Geist Mono labels and a 500 maximum weight; cards, menus and dialogs take the mark's asymmetric corner radius; New Message and Send share one flat primary control; and the mail list shows skeleton cards while loading and a designed empty state when an inbox category is clear. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Selection is now a filled state, never an outline: sidebar, settings, segmented and theme choices use the soft accent fill with its own ink; unread mail marks in the left gutter beside the pin; sorting chevrons and account dots use calmer brand-derived hues; row timestamps drop the label casing; conversation action links reveal on hover or focus; load failures get a designed error state; and the reader's empty header band and gray envelope give way to the quiet brand mark. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Mail cards are three lines: account and status lead the preview line inline and keep their own line only when no preview shows. The selected card takes a soft accent fill without a side bar, account dots use four distinct brand hues, collapsed conversation messages compress to a single line with actions on hover, secondary buttons are filled rather than outlined, and toasts drop their borders. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Card meta reads "Account · Status · preview" on one shared baseline, and the unread dot and pin track the sender line at every text size. The compose body shows only its left focus bar, the format bar uses small buttons with hairline dividers, provider glyphs render monochrome, the Commands button shows its shortcut hint, and the stray hairline under the settings dialog's history arrows is gone. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Color now carries meaning: letter avatars take one of four brand-derived tints per sender, attention reasons render as an accent pill, Gmail labels are neutral chips, and mail bodies style quotes, code and links in brand tones. The toolbar search keeps a usable width while shortcut hints yield first, search results sit under a single bar, empty statuses leave no stray separator, zero counts recede, and the Attachments heading uses the shared label style. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Post-review polish: a conversation reads its subject once at the top, the reader footer is one row of uniform links, the compose action row stays on the shared footer track, the pin moves onto the sender line beside the timestamp, and the search field caps at 480px. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Review fixes: card meta keeps the full account and status names so the preview line reads whole, row and select-all checkboxes use a stronger outline that holds 3:1 contrast in every theme, the load-failure mark carries the error colour, skeleton bars stay visible in dark themes, Offer times matches the other reader footer links, and attachment actions are quiet compact buttons. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Second review pass: the side-by-side list widens to 31vw (up to 448px), formatted-mail prose caps at 70ch while sender tables stay full width, collapsed conversation rows tighten to 30px, skeleton bars read in light themes too, the opened-mail toolbar gives Read, Track and Meeting distinct icons and divides the scheduling pair off, search results keep the select-all on one 44px header row with a quiet Fetch Sent, compose fields share one label column with Send on the form's edge, and selected cards take the small mark radius. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Third review pass: the reader shows one designed placeholder whenever no email is open while a clear or failed list centres across the whole workspace, dark read cards recede to softened inks while unread stays at full weight, label chips share a 22px pill in the small mark radius, the reader toolbar settles into 32px cells, conversation subject and rows share the 24px inset and collapsed dividers fade, every header puts the select-all on one shared selection gutter, custom themes keep a visible checkbox edge, isolated formatted mail gets the same 70ch prose measure, the Settings rail widens to 232px with 32px segmented controls and muted disabled options, error toasts take the danger tint, and the list widens with larger text up to 560px. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Fourth review pass: the list width actually follows the text-scale preference, the list header keeps a stable select-all cell and unread-dot column when mail opens, the keyboard cursor reads as an accent outline instead of a fill while the reader is empty, loading skeletons draw on the real row grid with a date stub and the reader hint reserves its line, the Settings dialog takes the large mark radius with a fading scroll edge and 32px theme buttons, the account scope pill recedes beside a selected mailbox, reader toolbar glyphs render larger in their cells, the compose envelope gets a 12px label inset on 36px rows, dark sidebar labels step down to `--nav-ink`, collapsed conversation and attachment rows tighten to 26px and 36px, and sticky date headers stay opaque over scrolling cards. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Fifth review pass: an expanded conversation header keeps only its chevron, selection note and time with the unread dot in the left gutter, card meta reads in secondary text with an 8px space before the preview, inbox tabs wrap to two named rows beside the reader with a plain muted count style, settings group headings share the rail's mono label and theme cards share one hairline frame, the connected-accounts line can wrap, card avatars scale with text, dark avatar tints gain a rose step and a lighter photon fill, the dark skeleton reads at about 1.7:1, the reader hint uses the UI font with small key chips, Reply all stands out in the quiet footer, the view title holds a fixed slot so search stays put, and File limits is 12px muted. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Sixth review pass: every card's sender shares a fixed importance-marker slot so names start at one x, the expanded conversation header folds into the sender block as a gutter chevron with the selection note beside the date, category tabs wrap only when the reader takes space with the select-all on the first row's line, empty and error states share one flat mark tile, dark dividers lose the doubled highlight, the error body loosens to 34ch at body weight, the cursor outline works at every width, the account scope reads as an accent tick, the sidebar scrolls clear of its footer, the compose From row joins the other 36px envelope rows with the saved status beside Keep draft, and the quiet disclosures use the shared chevron glyph. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Seventh review pass: the compose send bar keeps its divider and height inside the compose column so the list runs to the window bottom, the clear-inbox tile uses the shared masked glyph, the saved status is 12px muted text 20px past Keep draft, the composer's attach, format, body and Undo delay rows join the envelope's 12px inset with a divider before Delete draft, inbox tabs break three per row beside the reader, the error body widens to 40ch, reader labels render as plain muted text, gutter unread dots clear the cursor outline, and the small glyphs — provider marks, importance marker and pin, search glass and row checkboxes — follow the text scale like the nav icons. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Eighth review pass: inbox tabs shrink their names instead of crossing the list edge beside the reader, the collapsed conversation chevron rides the same gutter x and its names the same sender x as the expanded message with the unread dot centred in the avatar slot, the selection note is accent text, the load error stays on one balanced line, card avatars and the remaining dots scale with text, the sidebar scroll region clears its footer, the compose envelope and body take the small mark radius, zero counts hide in the sidebar, the category picker sizes to its content, and the sticky date header covers the row band under it. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Sender colors can no longer hide code text: isolated and inline code blocks always paint the veil-safe code ink, descendant foregrounds and backgrounds are cleared inside code, and links and quotes inside code take the code ink with links keeping their underline, so custom palettes cannot render code invisible on its own surface. ([#218](https://github.com/collection-of-things/emc2/pull/218))
- Compact density now compresses the list beside the reader: cards become two 48px lines (sender and subject, with the account and status trailing the subject inline) instead of staying at comfortable height. Switching density keeps keyboard focus on a focused private-subject reveal control beside the reader, and on its message row at full width. ([#218](https://github.com/collection-of-things/emc2/pull/218))

### Fixed

- Report when saving the first provider key cannot turn on automatic replies, so setup does not silently leave reply proposals disabled. ([#215](https://github.com/collection-of-things/emc2/pull/215))

- Search finds what you type. A short word such as a sender name no longer matches almost every email: one-typo matching made "ando" match "and" and "skip" match "ship" and "slip". Words now match exactly first; close spellings are used only when nothing matches exactly, and the list says so. CLI and MCP `--syntax app` follow the same rule. ([#212](https://github.com/collection-of-things/emc2/pull/212))
- Plain-text replies no longer show raw `>` quote lines: quoted history renders as nested blocks collapsed behind a Show quoted text button, wrapped quote lines rejoin, and collapsed conversation rows preview only the reply text without signatures or "On … wrote:" lines. ([#211](https://github.com/collection-of-things/emc2/issues/211))

## 0.2.29 - 2026-11-03

### Fixed

- Show images now loads images whose host refuses to display them on other sites, such as the Claude Duet welcome email, by retrying them once through the mail service instead of leaving grey placeholders. ([#209](https://github.com/collection-of-things/emc2/pull/209))

## 0.2.28 - 2026-11-03

### Added

- Settings > Privacy lists names to always hide and names to keep visible, and shows the names Emc² learned from your mail with a Keep visible action. The lists stay in encrypted storage. ([#207](https://github.com/collection-of-things/emc2/pull/207))

### Fixed

- Align Offer times with the other reader actions, matching their text size and removing its surrounding borders and extra spacing while preserving the keyboard focus ring. ([#199](https://github.com/collection-of-things/emc2/issues/199))
- Keep business sender names such as Kickstarter visible while personal information is hidden, and load their images and links after Show images instead of grey placeholders. ([#207](https://github.com/collection-of-things/emc2/pull/207))
- Hide your own name in mail whose headers omit it, using names learned from all cached mail and your Sent From name, and hide US-style postal addresses. ([#207](https://github.com/collection-of-things/emc2/pull/207))

## 0.2.27 - 2026-11-02

### Fixed

- Hide correspondent names and custom account labels while personal information is hidden: the sender and every To/Cc display name of the shown message are masked on per-message surfaces, accounts show neutral `Account N · Provider` labels, avatars drop provider logos whose URLs expose sender domains, compose To/Cc/Bcc, Subject and body values hide until focused, a masked invalid recipient still fails send validation, and a selected work item's detail adopts its source message's privacy context. ([#191](https://github.com/collection-of-things/emc2/issues/191))
- Keep website brand masks visible in forced-colors mode and check generated icons before release builds. The check compares decoded pixels, so encoder differences between platforms do not block a release. Clarify reply-draft approval, token privacy, browser setup, sender-logo lookups and platform storage in the guides. ([#197](https://github.com/collection-of-things/emc2/pull/197))
- Render desktop and browser icons from vector artwork at each size, smoothing jagged logo edges and keeping Windows installer icons sharp across display sizes. ([#197](https://github.com/collection-of-things/emc2/pull/197))

### Changed

- Introduce Emc² with coloured brand artwork, a short product overview and a compact installation guide in the README. Detailed instructions now live in topic guides for accounts, daily mail, browser access, AI, backups and development. ([#197](https://github.com/collection-of-things/emc2/pull/197))
- Use the brand logo across the website header, footer and inbox demo, with matching website icons. ([#197](https://github.com/collection-of-things/emc2/pull/197))
- Open the Commands dialog instantly, collapse the sidebar on the documented spring curve, and remove unused entrance animations. ([#197](https://github.com/collection-of-things/emc2/pull/197))

## 0.2.26 - 2026-11-02

### Added

- Mask account emails, participant names, email addresses, Message-IDs and thread gap references in CLI and MCP mail output with `--redact` and `redact: true`, guarded by version 1 `capabilities.redaction` so older apps fail closed instead of ignoring redaction. ([#193](https://github.com/collection-of-things/emc2/issues/193))
- Repeating a contact import now previews new, changed-name, unchanged and missing-from-the-file counts, and can update changed saved names through an explicit per-import choice. Import still never removes contacts. ([#192](https://github.com/collection-of-things/emc2/issues/192))

### Changed

- Remove the sidebar toggle from the sidebar header. Hide or show the sidebar with the `[` shortcut (customizable in Keyboard and mouse) or the Show / hide sidebar command; the toolbar keeps a Show sidebar button while the sidebar is hidden. ([#196](https://github.com/collection-of-things/emc2/issues/196))

## 0.2.25 - 2026-11-01

### Changed

- Add the Emc² brand mark as `public/favicon.png`. ([#195](https://github.com/collection-of-things/emc2/pull/195))

## 0.2.24 - 2026-11-01

### Security

- Bound mail formatting and IMAP search processing, reuse conversation work during agent review, and keep notification refreshes independent of message body size. ([#181](https://github.com/collection-of-things/emc2/pull/181))
- Require confirmed IMAP identities for archived-message changes, encrypted remote sorting connections, and safe provider/credential pairing. ([#181](https://github.com/collection-of-things/emc2/pull/181))
- Review unverified calendar changes against the existing event. Restored drafts must be prepared again before sending calendar data. PDFs remain available to download; in-app PDF preview is disabled until it has a memory bound. ([#181](https://github.com/collection-of-things/emc2/pull/181))
- Keep Android mail parsing and TLS checks bounded and fail closed, and protect Send confirmation from screen capture. Isolate bootstrap benchmark authentication and provider settings. ([#181](https://github.com/collection-of-things/emc2/pull/181))
- Validate decision-model keys as one pair with the effective provider, resolve backup account prefixes in a single bounded pass, and keep inbox classification linear on hostile subjects. Android now rejects mailbox counts and literal announcements before JavaMail allocates for them. ([#189](https://github.com/collection-of-things/emc2/pull/189))

### Added

- On phones, swipe a mail row left to archive, right to toggle read/unread, or hold to select. Mail gestures have their own switch in Keyboard and mouse settings; swipe actions pause during bulk selection. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Connect a phone to a headless host with `npm run phone:link`: open the private one-time link and save a passkey without a second host-screen approval. Existing QR pairing still requires matching-code approval. ([#187](https://github.com/collection-of-things/emc2/pull/187))

### Changed

- Use the closing brand image for website link previews, replacing the old inbox screenshot with the Emc² logo and “Email at the speed of light. Inbox, weightless.” ([#190](https://github.com/collection-of-things/emc2/pull/190))
- On phones, swipe right for Back and left for Forward, or swipe a notification to dismiss it. Turn navigation swipes off in Keyboard and mouse settings. Scrolling, zoom, form controls and browser edge gestures retain their normal behavior. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Remove repeated page descriptions and form coaching. Search options opens help and older-mail search on demand; operation errors and results use the notification stack. Browser notifications can chime after interaction and respect Sound off. Approval and recovery controls remain available. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Choose a full-width reader toolbar in Appearance: combine categories and action icons, show actions only, or keep two rows. The choice is saved and works in narrow windows too. Inactive Inbox tabs show their icon and unread count; the active tab keeps its full name. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Use the full Emc² logo, including its symbol, in the sidebar and sign-in pages, with matching app icons for browser shortcuts and desktop icon formats. Light and dark logos follow the interface appearance. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Fit mail cards and notifications to their visible details, tighten Today, Projects, drafts and Settings spacing, and keep short confirmation messages and Undo together. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Keep the view name and search together in a compact toolbar, align sync status and Settings in the sidebar footer, and give calendar events more room beside a smaller month navigator. Dates show the full scheduled count and title-only previews; times and every entry remain available in the larger day list. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Bring the frontend rebuild layout to the current app: Workspace-first navigation with an account footer, source icons, a compact breadcrumb band, inset mail and draft previews, and document surfaces across reading, work, Calendar, Contacts and Settings. Comfortable mail cards keep their measured scrolling at every width; compact density remains available. Keep dark selection and scrolling date headings readable, preserve compact selection spacing, and open Accounts from the footer. The empty-account footer announces Connect an account. Keep current mail actions, rich drafts, attachments, scheduled sending and protected browser access. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Rebuild the marketing site as a static Astro page, replacing the Lakebed capsule. It leads with a working demo inbox over a public-domain painting, then a keyboard command demo, interface crops, privacy cards, a comparison with Thunderbird, Mailspring and Spark, per-platform downloads and an FAQ. Download buttons link the exact installer for the visitor's system with its size and SHA-256 checksum from the latest release. Star and download counts load in the browser from the public GitHub API and stay hidden when unavailable. The header and footer link both GitHub and git.cafe. Any static host can serve the build. ([#184](https://github.com/collection-of-things/emc2/pull/184))
- Count marketing-site page views with Vercel Web Analytics, which sets no cookies and reports only from a Vercel deployment with Analytics enabled. The desktop app still sends no telemetry. ([#184](https://github.com/collection-of-things/emc2/pull/184))
- Give the marketing site light and dark themes. It follows the system setting until the visitor picks one with the header toggle, which is remembered. The dark theme is neutral black with white text, the demo inbox switches to the app's dark scheme, and each painting swaps to a public-domain night counterpart. ([#184](https://github.com/collection-of-things/emc2/pull/184))

### Fixed

- Keep phone Contacts navigation compact, preserve horizontal Settings switches and round accent choices, and separate Agent review controls so they do not overlap. Move review guidance, connection setup, file limits and undo explanations into optional help; omit attachment counts on empty drafts. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Center selection checkboxes within mail cards and wrap bulk counts, sync waits and actions to keep every control reachable. Sent-only selections show only Pin, Unpin and Move to Trash. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Give phone and tablet mail the available reading width, keep every Inbox category reachable through a compact picker, and use readable cards in both density settings. Phone cards use smaller outer gaps without shifting text during selection. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Accept fresh phone setup links in an already open pairing tab, resume approval after browser history restores the page, and keep late responses from disabling the current invitation. Connection errors no longer claim that another setup is waiting. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Preserve mail-list scroll during background content updates, keep bulk controls reachable with larger text, and prevent unread dots from covering timestamps. Headless setup accepts trailing-slash host URLs, avoids loading profile data and explains sync/update waits. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Keep mail text aligned when selection checkboxes disappear, avoid scanning the mailbox again on each selection, show sync waits beside the selected count, and inset the Projects empty message. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Load the phone sign-in and pairing controls when the browser app is installed beneath a hidden directory. ([#187](https://github.com/collection-of-things/emc2/pull/187))

- Delete saved drafts without waiting for a full mail-cache scan. Unused attachments still count toward storage limits until cleanup, normally during the daily idle inventory; compact storage to reclaim them sooner. ([#180](https://github.com/collection-of-things/emc2/issues/180))
- Keep the marketing site's feature demo windows inside their panel on phones instead of cutting off the left edge, and lighten the site's rendering: paintings render at no more than one device pixel, stay still on touch screens and narrow windows, and the canvases no longer keep a copy of each frame. ([#190](https://github.com/collection-of-things/emc2/pull/190))

## 0.2.23 - 2026-10-30

### Added

- Search cached mail from the CLI and MCP with the app's field, phrase, exclusion,
  read-state and date syntax. Filter local pins and inspect snooze return times;
  the CLI rejects unsupported options on older apps to prevent silently widened results. ([#175](https://github.com/collection-of-things/emc2/issues/175))
- Prepare reviewed CLI draft proposals with multiple To recipients and Bcc.
  Approval preserves the recipients in editable Drafts and never sends mail. ([#175](https://github.com/collection-of-things/emc2/issues/175))

### Changed

- Read mail full width like Gmail: the subject, sender, labels and formatted body span the reader instead of a centered 820px column, so sender-centered tables stay centered on wide panes.
- Replace Size rows by importance with a small filled importance marker before the sender on high-relevance mail, in the sorting-reason color. Every row keeps one height in each density.
- The sidebar lists Mail views before Workspace views.
- Category tabs and bulk selection share one rail with a select-all checkbox.
- The conversation reader hides its coverage notes behind a disclosure and shows single emails without thread chrome, apart from Gmail's Load full conversation link.

### Fixed

- Keep mail selection checkboxes and Select all usable while mail syncs; bulk actions wait for sync and say so. ([#178](https://github.com/collection-of-things/emc2/pull/178))

- Show only applicable mail-row hover actions, in the reader toolbar's order: Archive or Move to Inbox, Snooze, Trash, Reply, read state and Pin. ([#178](https://github.com/collection-of-things/emc2/pull/178))

- Identify malformed MCP app queries with a stable validation code and guidance
  to check quotes, fields and dates. ([#175](https://github.com/collection-of-things/emc2/issues/175))

- Bound PDF preview parsing and page rendering with a worker budget so a stalled or malicious file cannot pin the renderer. ([#167](https://github.com/collection-of-things/emc2/pull/167))

- Make reply-prefix stripping, notification tag removal, message preview markers, inline style checks, inbox code detection, sorting phrases, privacy name hiding, contact import validation, compose list conversion and workspace backup account matching linear or bounded on untrusted input. ([#167](https://github.com/collection-of-things/emc2/pull/167))

- Resolve agent provider hosts once and pin the connection to a validated public address so DNS changes cannot redirect API keys to private addresses. Never send a saved decision-provider key to a different provider; the key is cleared when the provider changes. ([#167](https://github.com/collection-of-things/emc2/pull/167))

- Answer IMAP flag and label questions from summary metadata instead of reopening encrypted records, cap IMAP search result counts, reuse the confirmed archive-move binding for archived actions, require an independent date and subject match for recovered archived mail before a destructive move, and refuse Archive when the server cannot confirm a MOVE. ([#167](https://github.com/collection-of-things/emc2/pull/167))

- Verify the live MCP endpoint the app reports before copying an OpenCode configuration, and keep provider credentials out of isolated test and benchmark processes. ([#167](https://github.com/collection-of-things/emc2/pull/167))

- On Android, verify TLS certificate hostnames with the platform's strict single-label wildcard rules before credentials are sent, reject oversized IMAP literal announcements (without misreading message content as one) and MIME boundary declarations before allocation, and keep the send-confirmation recipient off screenshots. ([#167](https://github.com/collection-of-things/emc2/pull/167))

- Preserve bounded partial IMAP search results and allow recovery of an unbound archived message when its subject matches and its envelope date is absent; a present date must match. Privacy mode hides the whole text when there are more names, or longer names, than its bounded matcher covers, instead of leaving them visible. ([#167](https://github.com/collection-of-things/emc2/pull/167))
- Pin and unpin a message without waiting for an ongoing mail sync to finish ([#171](https://github.com/collection-of-things/emc2/issues/171)).
- Complete a task from its Today or Projects checkbox, or from its details in Calendar and the other work views, preserving unfinished project decisions, save recovery and focus when returning from tasks or source emails ([#172](https://github.com/collection-of-things/emc2/issues/172)).
- Align the bulk-select checkbox with the row contents and keep the unread dot clear beside it, on both wide rows and side-by-side cards.
- Keep the toolbar update control clear of the privacy button beside drawn right-side window controls.

## 0.2.22 - 2026-10-30

### Fixed

- Fix "Unexpected end of JSON input" when loading large cached-mail snapshots in clients that decode only the first gzip member of a compressed response ([#168](https://github.com/collection-of-things/emc2/pull/168)).

## 0.2.21 - 2026-10-29

### Changed

- Pull requests now get typecheck and test CI automatically, without a `ci` label. Documentation-only changes are skipped, and the monthly run cap applies again only if the repository becomes private ([ADR 0105](docs/adr/0105-automatic-public-pr-ci.md)).

### Fixed

- Open cached conversations without decoding unrelated message bodies, and compress large cached-mail snapshots to reduce startup transfer time in the browser and desktop ([#164](https://github.com/collection-of-things/emc2/issues/164)).

- Avoid overlapping browser session checks and allow slow private connections more time to verify access. Origin failures now return readable API errors instead of JSON parsing errors ([#160](https://github.com/collection-of-things/emc2/issues/160)).

## 0.2.20 - 2026-10-28

### Fixed

- Keep isolated formatted email at the full available message width after mounting, instead of applying the narrower plain-text line limit ([#157](https://github.com/collection-of-things/emc2/pull/157)).

### Documentation

- Update the MIT license attribution.

## 0.2.19 - 2026-10-28

### Added

- Support 20 outgoing attachments and 25 MiB total through raw local uploads and encrypted attachment references. Keep small legacy drafts readable, stream referenced messages with provider size preflight, and preserve bytes for drafts and uncertain sends.
- Offer cancellable, bounded Gmail and IMAP part downloads for large received attachments. Keep automatic imports small and distinguish unparsed bodies from files not downloaded yet. IMAP accounts still save the exact sent message to Sent, without Bcc.
- Include uploaded draft attachments in encrypted workspace backups and restore new account-bound references atomically. The encrypted backup limit is 128 MiB ([#86](https://github.com/collection-of-things/emc2/issues/86), [#87](https://github.com/collection-of-things/emc2/issues/87)).
- Back up local workspace data in a passphrase-encrypted file and preview a merge before restoring. Existing records are preserved; credentials and cached mail bodies are excluded ([#86](https://github.com/collection-of-things/emc2/issues/86)).
- About and storage shows the running version and update status. Browser sessions show a short build ID and can check whether they match the host; desktop sessions use the existing stable-release checker ([#143](https://github.com/collection-of-things/emc2/issues/143)).
- Linux web hosting can stage and verify published stable releases, drain before switching, and restore the previous compatible build after failed startup. Failed releases require an explicit retry. Service and timer templates are provided; operators enable deployments explicitly ([#109](https://github.com/collection-of-things/emc2/issues/109)).

### Fixed

- Treat attachment admission refusal as a known pre-submission failure and release scheduled attachment holds.
- Reject workspace exports with unrecoverable removed-account references and enforce destination draft/template limits before backup previews and imports.
- Restore visible shared-button styling for custom-theme actions, including Create theme and Import theme.
- Give Projects, Agent review and All cached distinct sidebar icons so they are easier to distinguish from Contacts, Inbox and Drafts.
- Allow macOS updates from a read-only launch copy when exactly one canonical, writable Applications installation matches the running bundle. Recheck its digest before replacement without changing quarantine or Gatekeeper.
- Preserve sender foreground contrast, live text-size preference changes and configured Enter shortcuts inside isolated email content.
- Preserve supported sender colors, class-based columns and responsive width rules in an isolated email document. Scripts, remote styles and fonts remain blocked; privacy and per-opening image consent still apply ([#135](https://github.com/collection-of-things/emc2/issues/135)).

### Documentation

- Clarify canonical contribution targets, stack dependencies, latest-target rebases,
  verification and review identities, and completion comments with reciprocal fix
  links across GitHub and git.cafe. Repository contribution procedures take
  precedence over generic personal skill defaults.
- Add README instructions for saved search views, Contacts imports and reviewed unsubscribe actions, and update the product capability summary.

## 0.2.18 - 2026-10-28

### Added

- Save cached-mail searches and filters as encrypted named views. Open, rename or delete them from Commands; reopening restores the account, mailbox, query, filters and sort. Names and unfocused search text stay hidden in privacy mode ([#57](https://git.cafe/collection-of-devs/aggregate-mail/issues/57)).
- Review sender-provided unsubscribe destinations in the reader. Confirm a direct HTTPS request, prepare a normal mailto draft, or check and open a manual link in the system browser. Unsafe destinations are refused, and nothing unsubscribes automatically ([#58](https://git.cafe/collection-of-devs/aggregate-mail/issues/58)).

- Open Contacts from the sidebar, find saved people or recent recipients, and import Google, Yahoo, Outlook-compatible CSV or UTF-8 vCard exports. Preview before saving; existing contacts stay intact and imported addresses appear in recipient suggestions. No developer account or paid service is required ([#138](https://github.com/collection-of-things/emc2/issues/138)).

### Changed

- A single email opens without a duplicate conversation heading; message actions and errors remain available ([#138](https://github.com/collection-of-things/emc2/issues/138)).

### Fixed

- Keep conversation history diagnostics in collapsed details, space message headers into readable rows, and show one applicable read-state action in each mail row ([#138](https://github.com/collection-of-things/emc2/issues/138)).
- Remember paired browsers across idle time, tab closes and host restarts. Retry temporary outages without discarding drafts or requiring another unlock. Keep explicit Lock and Remove device controls.
- Guide phone setup with styled sign-in and pairing pages, phone-initiated requests, QR or direct setup links, reload-safe approval and clear recovery instructions. Keep unopened invitations limited to two minutes and allow ten minutes to finish a claimed setup.

## 0.2.17 - 2026-10-27

### Added

- Schedule sends for tomorrow morning, Monday morning or a custom local time. Review, edit, cancel or reschedule them in Scheduled; missed or uncertain sends are never retried automatically ([#60](https://github.com/collection-of-things/emc2/issues/60)).

- Add Undo send with an encrypted outbox and a composer delay control. Recover pending mail for review after restart or sleep; never retry an uncertain submission automatically ([#55](https://github.com/collection-of-things/emc2/issues/55)).
- Forward cached mail as plain text, address multiple To recipients and add Bcc, with encrypted draft recovery and explicit attachment omissions ([#51](https://github.com/collection-of-things/emc2/issues/51)).
- Read cached conversations inline, expand individual messages and choose an explicit message for actions. Keep history gaps visible and remote images blocked until activated for each opening. [#54](https://github.com/collection-of-things/emc2/issues/54)

- Undo single-message Pin/Unpin and Snooze/Return from the confirmation or Commands. Changed mail is protected from stale Undo. [#69](https://github.com/collection-of-things/emc2/issues/69)

- Select messages across accounts and triage up to 200 at once, with per-message outcomes and confirmed Trash. Ctrl/Cmd+A selects the current filtered list. [#52](https://github.com/collection-of-things/emc2/issues/52)

- Mark mail unread or move archived mail back to Inbox from message actions, Commands or customizable shortcuts. [#53](https://github.com/collection-of-things/emc2/issues/53)

### Changed

- Choose Comfortable or Compact spacing in Appearance. Settings, Commands and the density shortcut share a saved value; changing spacing or text size keeps the selected row visible. [#64](https://github.com/collection-of-things/emc2/issues/64)

- Open account Settings from readable keyboard-accessible warnings. Account status uses fixed safe messages and keeps Retry connection explicit. [#63](https://github.com/collection-of-things/emc2/issues/63)

- Show exact cached-search filters and sort order. Empty results can widen the search without losing the query or account; Back restores the previous scope. [#61](https://github.com/collection-of-things/emc2/issues/61)

- Notify browser users when the host has a new web build. Update when idle or choose Update now or Later; active editors and pending or uncertain writes prevent refresh. Restore the mail view and selected message afterward. Related to [#109](https://github.com/collection-of-things/emc2/issues/109).

### Fixed

- Keep inline conversation Forward actions bound to the selected message ([#124](https://github.com/collection-of-things/emc2/pull/124)).

- Keep browser update refresh paused when bulk mail actions report an unknown outcome.

- Keep formatted email tables readable and show supported embedded images in their original position after Show images, including recovery of older cached imports ([#133](https://github.com/collection-of-things/emc2/issues/133)).

- Keep midnight labels clear of the shaded outside-day notice in Calendar weeks that cross daylight-saving changes. [#130](https://github.com/collection-of-things/emc2/issues/130)
- Keep a newer composer open when delayed Forward preparation completes, and prevent duplicate Forward requests ([#51](https://github.com/collection-of-things/emc2/issues/51)).
- Keep draft dates clear of the Delete draft button and show the inbox's account labels and colour dots, including privacy-safe names when personal text is hidden. [#115](https://github.com/collection-of-things/emc2/issues/115)

### Documentation

- Give issue reports explicit scope, acceptance criteria and verification plans so contributors and agents can work from observable requirements. Separate planned checks from evidence, add missing bug-report environments and add privacy confirmations to feature requests.

- Make pull requests easier to scan with explicit problem and result fields, before/after evidence, rollback and affected scope. Keep verification, ownership and review in collapsed blocks, and document stack merging with verification and review for each layer. Related proposal: [#128](https://github.com/collection-of-things/emc2/pull/128)

## 0.2.16 - 2026-10-27

### Added

- Open Emc² on a phone through private Tailscale HTTPS. Pair with a one-use QR invitation, approve the matching code on the host, and unlock with a passkey. Revoke phone access from Settings. [#84](https://github.com/collection-of-things/emc2/pull/84)
- Add customizable two-key Gmail-style sequences and new shortcut defaults, including O to open, S to pin, B to snooze, A to reply all and G sequences for mail views. Retain single-key customization and existing saved bindings. [#112](https://github.com/collection-of-things/emc2/pull/112)
- Enable or disable mouse side-button history in Settings. Existing single-click and double-click opening preferences remain available. [#112](https://github.com/collection-of-things/emc2/pull/112)

### Changed

- Show account status before the full cached mailbox finishes loading. Mail counts remain unknown until the snapshot is complete, and a failed read offers Retry loading mail. [#108](https://github.com/collection-of-things/emc2/pull/108)
- Reduce repeated cached-mail copying and skip unnecessary database rewrites while preserving mail, attachments and drafts. [#107](https://github.com/collection-of-things/emc2/pull/107)
- Distinguish the receiving account from sorting status in All accounts, including compact rows. Hide redundant account labels when one account is selected and retain privacy-safe labels. [#104](https://github.com/collection-of-things/emc2/pull/104)
- Use a navigation drawer, compact Settings picker, larger touch controls and stacked reply context on narrow screens. Keep the saved side-by-side mail layout visible when no message is open. [#84](https://github.com/collection-of-things/emc2/pull/84)
- Refresh visible browser inbox state on return to the tab and every 15 seconds. [#84](https://github.com/collection-of-things/emc2/pull/84)

### Fixed

- Wait for a complete cached-mail snapshot before starting automatic browser sync, including after an initial read failure. [#108](https://github.com/collection-of-things/emc2/pull/108)
- Skip the empty reader when cycling keyboard focus with F6. [#84](https://github.com/collection-of-things/emc2/pull/84)

### Security

- Protect browser access with expiring sessions, host-approved phone pairing and origin/CSRF checks. Keep browser data separate from desktop profiles and protect browser encryption keys in the OS credential store without a weaker fallback. [#84](https://github.com/collection-of-things/emc2/pull/84)

### Documentation

- Require explanations when closing issues or pull requests, with links to merged fixes or ongoing work. [#113](https://github.com/collection-of-things/emc2/pull/113), [#114](https://github.com/collection-of-things/emc2/pull/114)
- Separate this release from legacy unversioned notes and require clear, source-linked changelog entries and matching published release notes for future releases.

## 0.1.5

- Ship the background tray, native new-mail notifications, shortcut bar, context menus, brand logos and UI refresh with Windows, macOS and Linux installers.
- Release every merged main push automatically as a patch version with published installers; minor and major releases stay manual.

## 0.1.4

- Show total GitHub installer downloads across Windows, macOS and Linux on the showcase website, with a ten-minute cache and the last successful count retained during GitHub outages.
- Rename the application to Emc². Installers are published as `Emc²-0.1.4-win-x64.exe`, `Emc²-0.1.4-mac-arm64.dmg`, `Emc²-0.1.4-mac-x64.dmg` and `Emc²-0.1.4-linux-x64.AppImage`.
- Carry an existing installation across the rename in one automatic step: the first launch under the new name moves `mail`, `settings.env` and `Local State` from the old app-data folder into the new one and marks the migration so it runs once. The old folder is left in place.
- Rename the local MCP server to `emc2`, so existing `claude mcp add --transport http` registrations must use the new name.
- Keep the Windows application id and the installer identity unchanged, so an installed copy is upgraded rather than installed alongside the old one.

## 0.1.3

- Add cross-platform CI and version-tag releases for Windows x64, macOS Apple silicon and Intel, and Linux x64 installers. Retain CI artifacts for one day and attach installer checksums to releases.
- Give each CI run and rerun a distinct application version and installer filename. Replace rebuilt platform artifacts on reruns. Keep tagged releases at the matching release version.
- Make HTTP and HTTPS URLs in email bodies clickable and keyboard accessible.
- Keep surrounding curly quotes outside email link destinations.
- Open HTTP links through the existing desktop browser handoff. Keep local API routes and unsupported protocols blocked.
- Keep message HTML escaped. In address privacy mode, mask URLs containing email addresses and omit their link targets.
- Record the inbox and Settings review in [repository knowledge](docs/KB.md).
- Document the synthetic browser checks and the untested native Windows handoff.
- Add project agent instructions and contributor guidelines with repository links, verification commands and mail privacy safeguards.
- Add unsigned macOS DMG and ZIP packaging with a macOS icon derived from the existing artwork. The Windows installer command is unchanged.
- Add native macOS menus and spacing for window controls. Keep the mail service running when a user cancels quitting with an unsent draft.
- Use platform-neutral encryption errors and document macOS app-data storage.
- Exclude local environment files, private keys, mail databases and session records from packages, and expand Git ignore rules.

## 0.1.2

- Existing Windows release with sender logos, address privacy controls and MCP settings.
