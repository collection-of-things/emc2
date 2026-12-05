# ADR 0167: Quiet typing focus in the native message editor

## Status

Accepted. Refines only the message editor's focus treatment in ADR 0163.

## Context

The message editor inherited the same separated accent ring as compact
controls. Around a large text area, that bright outer halo drew attention
away from writing. The owner requested a quieter typing indicator.

## Decision

- Only the multiline message editor replaces its outer focus halo with a
  muted neutral color on its existing 1px border. Keep the visible caret.
- Preserve validation's danger border, including while the editor is focused.
- Leave all other input/control focus indicators, field dimensions, padding,
  corner radii, composition, selection and editing behavior unchanged.

## Consequences

Light and dark message editors retain visible focus without the oversized
accent outline. The same treatment applies to floating compose and inline
Reply. This is not a global focus-ring or composer-size change. Native
Windows rendering remains separately unverified.
