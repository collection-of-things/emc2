# ADR 0238: Style blocks and background images in the native reader

Date: 2026-12-26
Status: Proposed
Extends: [ADR 0237](0237-typed-email-presentation.md)

## Context

ADR 0237 read attributes and inline styles only. Responsive email keeps its
column widths, hidden mobile copies and colors in `<style>` blocks, builds
columns from `inline-block` or floated boxes, and puts white text on background
images. Those messages lost their layout or showed content twice.

## Decision

- `server-rs/src/native_reader/sheet.rs` reads the `<style>` elements inside the
  message and feeds matching declarations into the typed style parser that
  inline styles already use. The service still emits numbers, booleans and
  fixed keywords, never CSS, class names or ids. External stylesheets, fonts and
  other at-rules are skipped.
- Selectors cover types, `*`, classes, ids, compounds, and the descendant and
  child combinators. Any other selector is dropped alone, so the rest of its
  rule still applies.
- `@media` is evaluated for a light desktop pane 900px wide, above the usual
  mobile breakpoints. Print, dark-only, negated and unknown queries do not
  match. The reader keeps adapting dark mode itself.
- The sheet size, rule and selector counts, and the matching and declaration
  work for one message have fixed budgets. When a budget runs out, the remaining
  elements keep only their inline styles.
- An image whose `width` or `height` attribute is 2 or less is a tracker,
  whatever a style block says about its size.
- A background image passes the same URL, privacy and image-toggle checks as
  `<img>`. The service does not emit one for a tracking-sized element or one
  that would draw nothing. The remote-image endpoint accepts a background only
  when rendering that same message emits it, so the two cannot disagree.
- Text on a loaded background image is checked against the image's average
  color, at 3:1 for the sender's own color. Without the image, the box keeps its
  background color and the usual 4.5:1 check.
- `reader_model.rs` folds rows joined by `rowspan` into stacks of boxes, and
  reads floated or `inline-block` siblings as rows of columns, broken where they
  no longer fit the width the sender laid them out in.
- A data table that cannot shrink without breaking words scrolls sideways.
- Links in wrapped text get one click target per line, placed where GPUI paints
  the text. GPUI's `InteractiveText` maps positions as if text were left aligned.

## Consequences

- Attribute selectors, sibling combinators, pseudo-classes, `@supports`,
  gradients, layered backgrounds and `calc()` stay unsupported.
- Text does not wrap around a single floated box. It continues below it.
- GPUI cannot clip an image to rounded corners, so a cropped or repeated
  background keeps square corners.
- Cells whose row and column spans interlock are drawn as plain rows, and so are
  data rows on both sides of a tall cell, because stacks do not share heights.
  A tall cell then stands in its first row with empty places below it.
- An email with only a background image shows its plain text part, when it has
  one, because the image may never load.
