# 0147: Quiet mail rows, a measured reader and one Settings grammar

Status: proposed, pending maintainer review
Date: 2026-11-30
Amends: the row hairlines and raised hover edge in [ADR 0127](0127-default-images-and-flush-mail-list.md), the reader subject and reply buttons described in DESIGN.md, and the Settings rail and column sizes in [ADR 0144](0144-readable-settings-and-resizable-composer.md)

## Context

A comparison with Superhuman, Slashy and Inbox Zero showed the mail list carrying several marks for one fact: unread mail had a tinted bed, bold sender, bold subject and bold date, and every row had a hairline. Account dots and status chips sat before the subject in full-width rows, so subjects did not share a left edge. The reader let subject and body run the full pane width with a 22px regular subject and pill reply buttons. Settings mixed heading sizes, an accent-tinted rail selection, bare shortcut rows and a duplicated assistants heading.

## Decision

Unread mail is sender weight 600 and subject weight 500 in primary ink; read mail is weight 400 in quieter ink. Dates are never bold. Rows have no unread bed, no dividing hairline and no raised hover edge; hover and the keyboard cursor are neutral fills, and the open message keeps a 2px accent edge. In full-width rows the account dot and status chip trail the snippet. Category, draft and work tabs use a neutral active pill and keep their hue on the icon. Row heights still come only from the `--mail-*` tokens.

The reader keeps subject, sender and body in one centered column capped at a 720px measure. The subject is 20px weight 600 over a 36px avatar, the body is 15px/1.6, the pin color is the `--pin` token, and reply actions are 32px outlined buttons with the control radius.

Settings uses a 20px/600 section title, 12px/600 sentence-case group headings, 10px cards with 44px rows, a 216px rail with a neutral active item and a centered 780px column. Each shortcut group is a card; the sequence control appears on hover or keyboard focus and stays in tab order. Only the destructive account action turns danger on hover. Empty states outside Settings cards are borderless and centered.

## Consequences

The list reads by weight and ink alone, so scanning relies on the type hierarchy rather than fills. Wide reader panes show margins beside the message. No markup, labels, IDs, shortcuts or behavior change; the layer is CSS at the end of `frontend-rebuild.css`.

## Verification

`src/message-style.test.tsx` pins the neutral cursor fill. Synthetic desktop inspection covered the inbox, split reader, every Settings section and the workspace sections.
