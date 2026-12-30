# ADR 0237: Typed email presentation in the native reader

Date: 2026-12-26
Status: Proposed
Extends: [ADR 0235](0235-canonical-gpui-design-system.md), message bodies only

## Context

The mail service kept only width, height, bold and italic from sender HTML, and
the GPUI reader drew every `<table>` as a bordered grid. Marketing and
transactional email nests layout tables five to eight deep, so a short account
notice became dozens of outlined boxes, with equal-width columns, duplicate
hidden content and no sender colors, buttons or alignment.

## Decision

- `server-rs/src/native_reader.rs` emits an optional `style` object of typed
  values: numbers, booleans and fixed keywords. It never emits CSS. Colors come
  only from literal hex, `rgb()` and named colors, lengths only from numbers,
  and sizes are clamped. Anything else, including `url()`, `var()`, `calc()`
  and `expression()`, is ignored. The tag and attribute allowlist is unchanged.
- The service drops hidden content before it collects the text to redact, so
  redaction still matches the visible text. Images in hidden content count as
  trackers and cannot return through the fallback images.
- `mso-hide:all` hides content only when it holds no usable link, because
  Outlook button markup puts it on the real button.
- `reader_model.rs` holds the layout decisions as plain functions: merging
  wrappers, telling data tables from layout tables, solving columns and fitting
  colors. `reader.rs` only draws the result.
- Layout tables are invisible. Only a table with header cells or visible cell
  borders, and at least two rows and two columns of plain content, gets row
  hairlines.
- Columns are solved at the 620px measure and drawn as flex items. A row whose
  columns would be unreadable at 300px wraps instead of shrinking.
- Text keeps the sender's color when it reaches 4.5:1 on the surface behind it,
  and uses the palette ink otherwise. Dark mode does not paint white or grey
  panels. A mid-tone button with a light label is darkened by up to a quarter
  so the label keeps its color.

## Consequences

- Older payloads still load, because every new field is optional.
- `<style>` blocks, media queries, web fonts, background images, floats and
  `rowspan` stay unsupported. Columns built from `inline-block` or floats stack.
- Column widths rely on estimated text widths, because GPUI measures text only
  after the elements exist.
- Every box in the reader must be a flex container with a definite width.
  Taffy 0.9 otherwise repeats its measurements at each nesting level, and a
  deeply nested email can take seconds to lay out.
