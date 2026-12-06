# ADR 0169: Centre search and brand the GPUI rail

## Status

Accepted. Refines only the header search position, brand ink, reader date
and sidebar after ADR 0168.

## Context

The owner asked for the search bar in the middle of the header, branding from
the brand kit, a quieter date in the reader and a cleaner sidebar. The composer
and all other controls stay as they are.

## Decision

- The header splits into equal title and control columns around the search
  field, which is capped at 480px, so search is centred in the header.
- Light ink uses brand Mass (`#150510`), so the lockup and headings match the
  brand kit's Mass-on-Lumen pairing. Dark ink stays Lumen (`#FFF3F2`).
- The reader's full date uses 12px Host Grotesk in muted ink instead of 10px
  Geist Mono.
- Sidebar headings and mail-list date groups use uppercase Geist Mono labels,
  as on the brand kit's typography board. Accounts show a small category dot
  instead of a letter avatar, zero counts are hidden, and the footer is one
  status line with a sync dot.
- Workspace, Mail and Accounts keep their order, rail width and row height.

## Consequences

Search stays visually centred while titles and controls change width. Status is
still announced in text; the dot only repeats it. Native Windows rendering
remains separately unverified.
