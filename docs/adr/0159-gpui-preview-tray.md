# ADR 0159: Keep the Windows GPUI preview service in the tray

Status: Accepted

## Context

Closing the opt-in preview previously quit both its window and mail service.
Mail sync should continue without retaining a hidden GPUI window or a Node
launcher. Electron remains the default application.

## Decision

A separate Win32 notification-area executable, with no GPUI application
initialization, owns the preview worker and its control pipe. The launcher
builds the executables, delegates to the tray and exits. Open launches a GPUI
child or focuses the existing one. The last window closes its own process.
A second tray launch in the same Windows session signals the existing host
instead of opening a second service. Quit the tray to switch profile modes.

Each frontend launch uses a new token installed through the private worker
pipe and acknowledged before spawn. The worker revokes the previous token
when the frontend exits. Keep the existing loopback and CSRF checks. Deliver
the install key only to the mail worker, not through arguments or to GPUI.
For an Electron profile, the host and worker retain the same Windows
singleton file lock for the worker lifetime (ADR 0152).

Quit holds pending Outbox entries for review and invokes the existing mail
quiescence routine. The worker retries while admitted operations or storage
maintenance are still running; it is not force-stopped to finish Quit. It
closes the listener and store before the tray releases ownership.

## Consequences

While hidden, only the Win32 tray host and Node mail worker are resident. No
Electron renderer, GPUI process or Node launcher stays open. This changes
process lifetime, not Electron, the benchmark harness, or the GPUI layout.
Native notification-area interaction and memory measurements are separate
from the service and lifecycle tests.
