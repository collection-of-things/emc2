# ADR 0239: Notices in the GPUI app

Date: 2026-12-26
Status: Proposed
Extends: [ADR 0050](0050-notification-details-and-local-audio.md),
[ADR 0150](0150-individual-notification-cards-and-layout-grammar.md) and
[ADR 0203](0203-account-notification-policies.md)

## Context

The GPUI Settings page saved notification preferences, but nothing delivered a
notice: new mail, sounds and action confirmations existed only in the Electron
app. The mail service already applies each account's policy and publishes what
passed it as arrivals.

## Decision

- The window reads arrivals from the state it already polls. The first snapshot
  only sets the starting point, so mail that is on screen is never announced.
- In-app notices keep the ADR 0150 cards. The three newest are visible and the
  rest wait behind one control. Failures stay until dismissed, whatever the
  preferences. Hovering pauses every timer.
- While the window is in front and in-app notices are on, they replace desktop
  notifications. Each batch plays at most one sound.
- Desktop notifications use the system service directly: Windows toasts under
  the existing AppUserModelID, `org.freedesktop.Notifications` on Linux and
  `UNUserNotificationCenter` on macOS. A worker thread owns the connection. If
  the service is missing, the app goes on without it.
- On Linux the default sound comes from the desktop's sound theme. Without that
  player, the app writes its own short tone to `XDG_RUNTIME_DIR` and plays it
  with PipeWire, PulseAudio or ALSA. Removing or replacing a custom sound stops
  it if it is playing.
- On Windows the tray announces mail while no window is open. The mail service
  writes `NEW_MAIL` and the plain, length-limited arrival fields to the private
  pipe the tray already reads. No port, token or key is involved. The tray
  clears its notifications when a window opens and when it quits.
- A click passes the email's id to the window: in memory when it is open, or as
  `EMC2_OPEN_MAIL` when the tray starts one.
- Sender, subject and preview stay off by default. Privacy mode hides them, also
  in cards already on screen, and clears delivered desktop notifications.

## Consequences

- macOS and Linux quit with their window, so mail that arrives later is not
  announced there.
- Privacy mode lasts as long as its window, so the tray cannot apply it.
- A desktop notification that outlives its process cannot open its email.
- Archive and Trash offer no Undo, because the mail service returns an undo
  token only for snooze and pin changes.
