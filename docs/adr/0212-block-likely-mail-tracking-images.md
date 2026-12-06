# ADR 0212: Block likely mail tracking images before loading

Status: Proposed; pending maintainer review.
Narrows the default image behavior in [ADR 0127](0127-default-images-and-flush-mail-list.md).

## Decision

Keep ordinary images on by default. Before constructing remote image elements,
the reader blocks known email-open endpoints, explicit tracking-pixel filenames,
and images with both dimensions declared as 2px or less. A single small side
or a percentage width is not sufficient evidence. CID and attachment images
are not remote trackers. New imports retain the classification in image
metadata so the text fallback can block pixels even without the original HTML.

Blocked trackers leave no placeholder. When HTML contains only trackers,
the plain-text alternative stays visible even after reveal. Plain-text and
styled-mail fallbacks keep cached ordinary images when images are enabled.
The fallback gallery also checks dimensions from discarded markup when the
image URL was retained in older metadata. The reader explains the
block above sender content. With images enabled and Privacy off, a native
button can reveal blocked images for the current message.
A new opening, disabling images or entering Privacy clears that choice. URL
validation, destination privacy checks, no-referrer and the existing network
fallback stay in force. Sender styles cannot restyle the reveal control.

## Consequences

Detection is heuristic. A tracker can look like an ordinary image, and a real
tiny image can be blocked. Older cached fallback metadata without HTML has
only the URL to classify. Loading ordinary or explicitly revealed remote
images can still tell the remote host that the message was opened. Turn off
images in the toolbar to prevent remote image loads entirely.
