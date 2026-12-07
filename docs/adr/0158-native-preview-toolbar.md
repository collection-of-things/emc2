# 0158. Group the native preview toolbar around cached-mail search

## Context

The preview split the search icon from its input and placed two mail sync
buttons in the window. The toolbar button looked like Electron's app updater.

## Decision

Group history, cached-mail search, and Commands and Filters in the 52 px
Graphite toolbar. Keep Privacy and Images together at the right. Put the
search icon and shortcut hint inside the search field and retain the existing
keyboard shortcuts and focus handles. Keep mail sync with its sidebar status.
Do not surface an app-update control in the preview: it has no updater bridge.
Electron's updater and its installer safeguards are unchanged.

Use the full Lumen lockup at its native aspect ratio on the source rail.
Keep Workspace, Mail, and Accounts in order. Use dedicated foreground, border,
and hover tokens for higher-contrast controls without changing the accent.
