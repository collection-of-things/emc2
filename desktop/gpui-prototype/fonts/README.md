# Bundled native fonts

Host Grotesk (interface and mail) and Geist Mono (metadata and shortcuts) are
embedded in the opt-in GPUI executable and registered with GPUI's text system.
Rendering does not download fonts or require a host font installation.

The unmodified variable TrueType files come from the Google Fonts repository:

- [Host Grotesk](https://github.com/google/fonts/tree/main/ofl/hostgrotesk)
- [Geist Mono](https://github.com/google/fonts/tree/main/ofl/geistmono)

Both are licensed under the SIL Open Font License 1.1; the adjacent OFL files
include their copyright notices and redistribution terms. Instrument Serif is
reserved for the future Today editorial heading, not mail or controls; that
screen is not implemented by the native preview.
