# 0145: Centered search and a compact toolbar

Status: proposed, pending maintainer review
Date: 2026-11-30
Amends: the leading-edge search placement in [ADR 0111](0111-compact-toolbar-placement.md)

## Context

The rebuilt toolbar mixed a flexible full-width search field with text-bearing Commands and unevenly sized tool controls. The wide Commands control carried its shortcut separately from search, while the sidebar selection had become a near-neutral fill even though the interface direction reserves accent color for current selection.

## Decision

The persistent toolbar centers a bounded search field in the available workspace. The empty field carries both the direct search shortcut and the platform Commands chord in its trailing edge. Commands becomes a compact icon-only control beside search, while search options, privacy, images, history and updates use consistent 32-pixel control heights with small uniform gaps. The sidebar selection wash uses the quiet accent-soft fill and ink while retaining the brand mark radius.

## Consequences

The toolbar has a clearer center and a less crowded right edge. The Commands shortcut remains visible without enlarging the Commands button. Sidebar selection is easier to identify, while the asymmetric mark shape remains scoped to Compose, Send and selection as decided in ADR 0144.

## Verification

Focused renderer tests cover the moved Commands hint and the scoped brand-shape rules. Synthetic desktop runtime inspection verified the centered search, control geometry, Commands opening, keyboard hints and selected-sidebar contrast at 1600×1089.
