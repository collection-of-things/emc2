# ADR 0156: Match the Electron Graphite shell in the GPUI preview

Status: proposed, pending maintainer review

The preview uses the Electron renderer's dark Graphite palette and shared
brand lockup. The Rust theme module holds the native typography, colors,
radii and pane dimensions. The source rail follows Workspace, Mail, Accounts;
the workspace has a single toolbar and a full-width Inbox until a detail
pane is needed. Inbox tabs use the existing snapshot classification. The
split remains resizable, and the composer docks on the right with the list
visible.

The preview does not implement Electron's search, advanced filters, bulk
selection, alternate themes or Workspace views. The list remains uniformly
virtualized, categories wrap rather than switching to a picker, and mail
actions stay bound to the highlighted row. The reader labels that scope
when the opened message differs. Drafts and Outbox remain in the plain-text
composer instead of opening separate full-page surfaces.

Privacy, image loading, focus traversal, profile isolation and delivery
behavior are unchanged. The synthetic launcher remains opt-in.
