# ADR 0151: Katagami Sans interface type

Status: Proposed
Amends: [ADR 0143](0143-discoverable-empty-states-and-interface-type.md).

## Decision

Bundle Katagami Sans as the default interface typeface. Import its variable
regular and italic faces from the Sans stylesheet in @katagami/fonts.
Keep system UI fallbacks and the existing specialized mono and serif faces.

## Consequences

The renderer serves the font locally. The Sans stylesheet defines separate
script ranges so it downloads only the subsets needed to display the text.
The application includes the SIL Open Font License with the font assets.
