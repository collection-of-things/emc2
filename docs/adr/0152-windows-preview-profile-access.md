# ADR 0152: Windows preview access to Electron profiles

## Context

The Windows GPUI preview will reuse the existing Node mail service. An existing
Electron desktop profile must keep its encrypted database and install key
without a conversion or a concurrent service opening the same store.

## Decision

- Use the existing Chromium Windows singleton `lockfile` in the specific
  Electron user-data directory. Hold a Windows write handle sharing only reads
  with delete-on-close until the Node service has closed the store. Electron's
  singleton holds the same kind of handle. The preview does not emulate
  Chromium's activation messages or take its startup-only named mutex.
- Read `os_crypt.encrypted_key` in `Local State`. Decode the base64 and remove
  the `DPAPI` marker before unwrapping the AES key with the current Windows
  user's DPAPI context. Authenticate and decrypt the `v10` AES-256-GCM
  `mail/key.protected` envelope, then require a canonical base64 install key
  encoding 32 bytes. Pass that unchanged to the Node mail service.
- Fail closed if the files are absent, unsupported, damaged, or cannot be
  decrypted for the current Windows user. Do not call DPAPI on the mail-key
  envelope itself and do not write `Local State`, `mail/key.protected`, or
  `settings.env`. Creating a new profile is outside this module.

## Launcher integration

Require `--profile` to select the existing `%APPDATA%\Emc²` profile. The
default startup stays synthetic. Resolve the install key only after acquiring
the singleton lock; duplicate the lock handle into the Node service before
passing the key through a private stdin pipe. The service then retains its
lock even if the launcher dies. The GPUI window receives only the loopback
port and desktop-session token. Existing origin and CSRF checks still apply.
Run the service with read-only connection configuration to preserve
`settings.env` and leave migration to Electron.

## Consequences

Same-user Windows profiles using Electron's `v10` format can be opened
without changing the encryption format or requiring Electron at runtime.
Electron may briefly retry its lock before refusing to start. Recheck the
isolated compatibility test when upgrading Electron or its Chromium base.
