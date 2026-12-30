# Install Emc²

[Back to the README](../README.md#guides)

Choose the desktop download for your system. Direct in-app updates and
source-build details are below.

## Install

[Releases](https://github.com/collection-of-things/emc2/releases/latest)
contains the desktop downloads. Choose the installer for your system.

| System | Download |
| --- | --- |
| Windows x64 | `.exe` setup installer |
| macOS, Apple silicon | `mac-arm64-gpui.dmg` |
| macOS, Intel | `mac-x64-gpui.dmg` |
| Linux x64 | `.AppImage` |

### Windows

Download the newest published Windows setup installer from
[Releases](https://github.com/collection-of-things/emc2/releases), named
`Emc2-<version>-win-x64.exe` in new releases. It installs for the current user and
creates Start menu and desktop shortcuts. Launch Emc² and connect accounts in
Settings.

The installer includes the native GPUI app and the bundled Rust mail service.
It stores your encrypted profile in `%APPDATA%\Emc²`. Update later in place from
**Settings → About and storage** (the app downloads the SHA-256 verified release
payload, replaces the binaries with automatic rollback on failure, and restarts
Emc²), or by running a newer installer.

To build it yourself instead, on Windows x64 with Node 24, Rust, the MSVC build
tools and NSIS, run `npm ci` and `npm run package:gpui`, then open the
`Emc2-<version>-win-x64.exe` it writes to `release/`. The installer is unsigned,
so Windows may show an unknown-publisher or SmartScreen warning.

### macOS

Published releases include `Emc2-<version>-mac-arm64-gpui.dmg` for Apple silicon
and `Emc2-<version>-mac-x64-gpui.dmg` for Intel. Drag Emc² into
Applications and open it there. The app requires macOS 15 or later and includes
the bundled Rust mail service; no separate runtime is needed.

Emc² keeps its encrypted mail data in `~/Library/Application Support/Emc2 GPUI`
and protects its key in Keychain. Installed bundles update in place from
**Settings → About and storage**, verifying the release asset's SHA-256 digest
against `SHA256SUMS.txt` before replacing the app with automatic rollback on
failure and restarting. You can also update manually by quitting Emc² and
replacing the app in Applications with a newer matching DMG.

Downloaded releases are ad-hoc signed and not notarized; macOS can still show
trust prompts or block opening. Checksums do not establish publisher trust. No
quarantine attribute is removed and Gatekeeper remains enabled.

### Build from source on macOS

Build on a Mac with Xcode and its Metal toolchain, Rust 1.99 or later via
[rustup](https://rustup.rs/), and [Node.js](https://nodejs.org/en/download) 24.22.1
or a newer 24.x release. No Apple Developer account or signing certificate is
needed. Select the Rust target for the Mac where the app will run:

```sh
git clone https://github.com/collection-of-things/emc2.git
cd emc2
target=aarch64-apple-darwin # Use x86_64-apple-darwin for Intel.
rustup target add "$target"
bash scripts/package-gpui-macos.sh "$target"
```

Open the matching DMG in `release/` and drag the app into Applications. The
script signs the app ad hoc and verifies the signature; it does not publish.

Do not remove quarantine or disable Gatekeeper to make a build launch. If
signature verification or startup fails, stop and report the error.

### Close the window or quit

On macOS and Linux, closing the last window quits GPUI and its bundled mail
service. Unsaved drafts require confirmation. Windows retains Open and Quit
in the tray menu.

### Linux

Download the x64 `.AppImage` from the latest release. In your file manager,
allow it to run as a program, then open it. It includes the native GPUI app
and Rust mail service and needs a Vulkan-capable driver, not Node.
Closing the app also stops the mail service. Update directly in place from
**Settings → About and storage** (SHA-256 verified with automatic rollback on
failure), or replace the AppImage manually without deleting your profile.

See the [GPUI Linux guide](../desktop/gpui-prototype/README.md#linux-x64) for
profile storage and source builds.
