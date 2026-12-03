# ADR 0156: Match the Electron Graphite shell in the GPUI preview

Status: proposed, pending maintainer review

The preview uses the Electron renderer's dark Graphite palette and shared
brand lockup. The Rust theme module holds the native typography, colors,
radii and pane dimensions. The source rail follows Workspace, Mail, Accounts;
the workspace has a single toolbar and a full-width Inbox until a detail
pane is needed. Inbox tabs, Mail views, counts and sync status use existing
snapshot data. The split remains resizable. The floating plain-text composer
is anchored at the bottom right without resizing the list; From is a dropdown
and the Drafts rail item opens the saved-draft and Outbox view in the card.

The preview does not implement Electron's search, advanced filters, bulk
selection, alternate themes or Workspace views. The list remains uniformly
virtualized with date groups, categories wrap rather than switching to a picker, and mail
actions stay bound to the highlighted row. The reader labels that scope
when the opened message differs. The reader shows the full local date and
recipient when available; Privacy hides dates and masks recipients. Unwired
Reply and Forward are absent. Trash uses a modal with trapped focus, a safe
default (Cancel) and separate confirmation.

Privacy, image loading, profile isolation and delivery behavior are unchanged.
The native surfaces add no animation. The synthetic launcher remains opt-in.
