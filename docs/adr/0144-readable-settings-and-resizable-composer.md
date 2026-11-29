# 0144: Readable Settings and a resizable composer

Status: proposed, pending maintainer review
Date: 2026-11-29

## Context

The first discoverability pass made Settings navigable but kept it too small for comfortable reading. The same pass also exposed two broader visual problems: the brand mark's asymmetric corner shape had become a general control radius, and the compact composer was fixed to three preset window states with no direct resize control.

## Decision

Settings uses a larger floating window with symmetric corners and a wider reading column. Ordinary navigation, controls, menus, notices and composer surfaces use neutral symmetric radii. The asymmetric mark shape remains scoped to brand moments and the two orientation cues the maintainer asked to preserve: the Compose/Send primary actions and the sidebar selection wash. It is no longer the interface's default control language.

Above the mobile breakpoint the composer is a larger floating bottom-right panel, up to 720 by 700 pixels at default. It remains minimizable and expandable, and in its docked state every edge and corner is a resize handle. Resizing is pointer-driven, bounded by the viewport and minimum usable dimensions, and does not change mailbox state. Inline replies and expanded or minimized composers keep their existing behavior.

## Consequences

Settings is easier to scan without changing its section model. The brand lockup remains in the sidebar, while working surfaces become visually quieter. Composer size is local, transient window state; it is not synchronized or persisted as account data.
