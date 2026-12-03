# ADR 0154: Drive native account setup and sync through the mail service

Status: proposed, pending maintainer review

The GPUI preview posts to the existing authenticated account and sync API.
The browser starts with a single-use launch URL and uses the registered
desktop Google callback. The preview owns that loopback port only while
Electron is closed. Its Node process substitutes synthetic providers and a
local OAuth exchange; it does not accept live account connections.

The native inbox merges cursor deltas by message identity and tracks account
sync status separately from its open reader. Benchmark launches use the
initial snapshot alone to keep the comparison workload unchanged.
