# Bundled native fonts

Windows and Linux builds embed **Inter** (interface and mail) and **Geist Mono**
(metadata, tabular counts and shortcuts) directly in the GPUI binary so rendering
needs no network access or host font installation. macOS builds use Apple's
native **SF Pro** via GPUI's `.SystemUIFont` (`.AppleSystemUIFont`) alongside
embedded **Geist Mono**.

The unmodified variable TrueType files come from the Google Fonts repository:

- [Inter](https://github.com/google/fonts/tree/main/ofl/inter) (`Inter[opsz,wght].ttf` -> `Inter.ttf`)
- [Geist Mono](https://github.com/google/fonts/tree/main/ofl/geistmono) (`GeistMono.ttf`)

Both are licensed under the SIL Open Font License 1.1; `Inter-OFL.txt` and
`GeistMono-OFL.txt` carry their copyright notices and redistribution terms.
`HostGrotesk.ttf` remains archived in this folder from earlier preview builds
and is no longer embedded in the app binary.
