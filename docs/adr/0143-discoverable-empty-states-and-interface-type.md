# ADR 0143: Discoverable empty states and interface type

Date: 2026-11-29
Status: Proposed; pending maintainer review.
Amends: [ADR 0135](0135-neutral-default-theme-and-reading-contrast.md) and
[ADR 0137](0137-handled-mail-and-agent-inbox-rules.md).

## Context

Handled was implemented as a sidebar destination that appeared only after its
first use. In practice the feature read as missing: a person cannot discover
where handled mail went before they have handled one. Interface type also used
the platform default, which gives macOS SF Pro but leaves Windows with a
different text rhythm and metrics. Settings grouped assistants under Advanced
and did not use the section descriptions already present in its data, making
important sections difficult to scan.

## Decision

- Handled remains visible in the sidebar even when empty. Its empty state
  explains that handling is local to Emc² and reversible.
- Empty workspace, contacts, assistant and settings lists use one shared
  empty-state treatment with a title, short explanation and optional action or
  icon instead of isolated plain-text notes.
- Inter Variable is bundled as the interface typeface on every desktop
  platform. Platform UI faces remain fallbacks if the bundle cannot load.
  Geist Mono and Instrument Serif keep their existing specialized uses.
- The Settings rail gains filtering, shows section descriptions beneath the
  section title, and groups sections as Connections, Mail, Assistants,
  Preferences and System rather than burying assistants in Advanced.

## Consequences

The sidebar has one more always-visible row. Empty views use slightly more
vertical space but explain the next action. Bundled font files increase the
application download and make text metrics consistent across platforms. The
Settings rail remains one level deep; broader visual reorganization of forms
and panes is separate work.
