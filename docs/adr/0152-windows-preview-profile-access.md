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

## Consequences

Same-user Windows profiles using Electron's `v10` format can be opened
without changing the encryption format or requiring Electron at runtime.
Electron may briefly retry its lock before refusing to start. Recheck the
isolated compatibility test when upgrading Electron or its Chromium base.
