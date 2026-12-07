# ADR 0201: Inbox startup and pinned views

Status: proposed, pending maintainer review

## Context

Saved views are available through Commands, but people switching between inboxes
need faster access and may want to keep a secondary account out of their combined Inbox.

## Decision

Store startup selection, ordered saved view IDs and excluded Inbox account IDs per
browser or desktop profile. Keep Needs attention as the default, with Today
available as an explicit choice. Resolve a saved startup
view after accounts, labels and saved views load. Replace the initial history
entry without overriding navigation already performed or restored after a browser
update. Open Inbox with a privacy-safe explanation when resolution fails.

Pin saved views in Settings → Inbox and show them under Mail, preserving the
Workspace, Mail, Accounts order. The sidebar offers keyboard- and pointer-operable
move and unpin controls. Use the same masked names as Commands when Privacy is on.
The unified Inbox preference applies only to Inbox with All accounts selected,
not individual account navigation, All cached mail, or provider operations.

Needs attention and Auto Label destinations can extend the selection after
[#304](https://github.com/collection-of-things/emc2/pull/304) merges. This change
does not depend on that PR.
