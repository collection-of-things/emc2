# 0162. Share the quiet mail grammar with the GPUI preview

## Context

The GPUI preview used a bright outline around every reader icon, a wide
reply prompt, blue selection fills and three-line split rows. These competed
with the message and departed from the quieter Electron interface.

## Decision

Apply the existing mail grammar from [ADR 0147](0147-quiet-mail-rows-measured-reader-and-settings-grammar.md)
to the opt-in native preview. This supersedes the category underlines,
three-line cards and reply prompt in [ADR 0160](0160-gpui-mail-list-and-reader-polish.md).

- Share sizing, ink and surface tokens in `theme.rs`. Set SVG ink explicitly
  for enabled, disabled and active states: GPUI does not inherit it from the
  parent control. Hover surfaces and focus outlines remain on the control.
- Reader and toolbar icons are borderless at rest in a 32px target. Hover uses
  a neutral wash; keyboard focus retains the high-contrast accent outline.
  Text inputs retain their stronger boundary. Secondary text buttons use a
  quiet hairline, not the input border. Compose and Send keep primary emphasis.
- Use neutral active category pills, mailbox and message fills. Keep the open
  message's accent edge and the unread badge on the avatar in both list layouts.
  Unread senders use weight 600, subjects 500, and dates remain quiet.
- Full-width rows are 40px; split cards are two lines at 54px. The second line
  contains the subject and trailing preview, never a third line. The virtual
  list and rendered rows use the same shared height tokens.
- Keep the view name before search and history at the trailing edge of the
  header. Preserve the native caption controls and drag area.
- Use a 20px/600 reader subject and 15px/1.6 body in the existing centered 620px
  column. Put pin and reply beside the date, not beside the subject. Body and
  compact 32px Reply/Forward actions align with the sender name when the reader
  is at least 600px wide; narrower panes drop that indentation.

## Consequences

Only presentation changes. Existing mail actions, native text editing,
keyboard focus, privacy and image handling remain in place. GPUI remains an
opt-in preview and Electron remains the default. Verify using synthetic
profiles; this change does not require live mail or saved-account access.
