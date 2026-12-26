//! Message reader pane, mail action bar, attachments and download persistence.

use std::path::Path;

use emc2_gpui_prototype::{
    mail::{Attachment, MailAction, MailView, Summary},
    mail_date,
};
use gpui::{
    Context, Div, FocusHandle, FontWeight, Pixels, ScrollStrategy, Window, div, prelude::*, px,
    relative, rgb,
};

use crate::{
    AttachmentState, ControlTooltip, Inbox, PRIVATE_SAVE_TYPES, download_dir,
    motion::{self, Inert, Reveal},
    now_millis, reader,
    shell::{icon_control, toolbar_icon, toolbar_toggle},
    theme, ui, write_download,
};

pub(crate) fn reader_icon(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
) -> gpui::Stateful<Div> {
    toolbar_icon(id, icon, label, focus, true)
}

impl Inbox {
    pub(crate) fn mail_controls(&self, reader: bool, cx: &mut Context<Self>) -> Div {
        let action_icon = if reader { reader_icon } else { icon_control };
        // Reader icons sit edge to edge so the toolbar fits READER_MIN.
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .when(!reader, |bar| bar.gap_1());
        if reader {
            bar = bar.child(
                reader_icon(
                    "reader-back",
                    "back",
                    "Back to list",
                    &self.mail_control_focus[7],
                )
                .on_click(cx.listener(|inbox, _, window, cx| {
                    inbox.close_reader(cx);
                    inbox.reveal_mail_row(inbox.selected, ScrollStrategy::Center);
                    inbox.focus.focus(window);
                    cx.notify();
                })),
            );
        }
        if let Some(snapshot) = &self.snapshot {
            if self.action_pending || snapshot.syncing || self.sync_pending {
                return bar
                    .text_color(rgb(theme::palette().muted))
                    .child(if self.action_pending {
                        "Saving mail action…"
                    } else {
                        "Syncing…"
                    });
            }
            if let Some(mail) = self.selected_mail() {
                let actions = [
                    (
                        "read",
                        if mail.unread {
                            "Mark read"
                        } else {
                            "Mark unread"
                        },
                        if mail.unread {
                            MailAction::Read
                        } else {
                            MailAction::Unread
                        },
                    ),
                    (
                        "done",
                        if mail.archived {
                            "Move to Inbox"
                        } else {
                            "Done"
                        },
                        if mail.archived {
                            MailAction::Inbox
                        } else {
                            MailAction::Archive
                        },
                    ),
                    (
                        "snooze",
                        if self.view == MailView::Snoozed {
                            "Unsnooze"
                        } else {
                            "Snooze 1 hour"
                        },
                        if self.view == MailView::Snoozed {
                            MailAction::Unsnooze
                        } else {
                            MailAction::Snooze { until: 0 }
                        },
                    ),
                ];
                for (index, (id, label, action)) in actions.into_iter().enumerate() {
                    if !self.view.allows(mail, action, now_millis()) {
                        continue;
                    }
                    let icon = match id {
                        "done" if mail.archived => "inbox",
                        "done" => "done",
                        "snooze" => "snooze",
                        _ => "read",
                    };
                    bar = bar.child(
                        action_icon(id, icon, label, &self.mail_control_focus[index]).on_click(
                            cx.listener(move |inbox, _, window, cx| {
                                inbox.focus.focus(window);
                                let action = if id == "snooze"
                                    && matches!(action, MailAction::Snooze { .. })
                                {
                                    MailAction::Snooze {
                                        until: now_millis() + 3_600_000,
                                    }
                                } else {
                                    action
                                };
                                inbox.act(action, cx);
                            }),
                        ),
                    );
                }
                bar = bar.child(
                    action_icon(
                        "trash",
                        "trash",
                        "Move to Trash",
                        &self.mail_control_focus[3],
                    )
                    .on_click(cx.listener(|inbox, _, window, cx| {
                        inbox.confirm_trash = inbox
                            .selected_mail()
                            .map(|mail| (mail.id.clone(), mail.account_id.clone()));
                        inbox.mail_control_focus[5].focus(window);
                        cx.notify();
                    })),
                );
            }
        }
        bar.when(self.undo.is_some(), |bar| {
            bar.child(self.undo_control(reader, cx))
        })
    }

    pub(crate) fn undo_control(&self, reader: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let action_icon = if reader { reader_icon } else { icon_control };
        action_icon("undo", "undo", "Undo", &self.mail_control_focus[6]).on_click(cx.listener(
            |inbox, _, window, cx| {
                inbox.focus.focus(window);
                inbox.undo_action(cx);
            },
        ))
    }


    fn attachment_list(&self, mail: &Summary, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_4()
            .border_t_1()
            .border_color(rgb(palette.rule))
            .child(
                div()
                    .text_size(px(theme::META_SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(palette.muted))
                    .child(format!(
                        "{} ATTACHMENT{}",
                        mail.attachments.len(),
                        if mail.attachments.len() == 1 { "" } else { "S" }
                    )),
            )
            .child(div().flex().flex_wrap().gap_2().children(
                mail.attachments.iter().enumerate().map(|(index, file)| {
                    let key = format!("{}:{}", mail.id, file.id);
                    let state = self.attachments.get(&key);
                    let name = if self.settings.privacy || file.filename.trim().is_empty() {
                        format!("Attachment {}", index + 1)
                    } else {
                        file.filename.clone()
                    };
                    let size = if file.size_is_estimate {
                        format!("About {}", theme::file_size(file.size))
                    } else {
                        theme::file_size(file.size)
                    };
                    let (detail, icon, label) = match state {
                        Some(AttachmentState::Saving) => ("Saving…".to_owned(), "sync", "Saving"),
                        Some(AttachmentState::Saved(_)) => {
                            ("Saved · Open".to_owned(), "forward", "Open file")
                        }
                        Some(AttachmentState::Failed) => (
                            "Download failed · Retry".to_owned(),
                            "download",
                            "Retry download",
                        ),
                        None => (size, "download", "Download"),
                    };
                    let id = mail.id.clone();
                    let file = file.clone();
                    div()
                        .id(("attachment", index))
                        .h(px(theme::FIELD_HEIGHT + 8.))
                        .pl_2()
                        .pr_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(theme::control_radius()))
                        .map(theme::outline)
                        .bg(rgb(palette.raised))
                        .cursor_pointer()
                        .hover(|chip| chip.bg(rgb(palette.control_hover)))
                        .tab_index(0)
                        .focus(theme::focus_ring)
                        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
                        .child(
                            div()
                                .size(px(28.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(8.))
                                .bg(rgb(palette.soft))
                                .child(theme::icon("paperclip").text_color(rgb(palette.muted))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .max_w(px(theme::ATTACHMENT_NAME_WIDTH))
                                .child(
                                    div()
                                        .text_size(px(theme::LABEL_SIZE))
                                        .text_color(rgb(palette.ink))
                                        .text_ellipsis()
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme::META_SIZE))
                                        .font_family(theme::META_FONT)
                                        .text_color(rgb(palette.muted))
                                        .child(detail),
                                ),
                        )
                        .child(theme::icon(icon).text_color(rgb(palette.muted)))
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.save_attachment(id.clone(), file.clone(), cx)
                        }))
                }),
            ))
    }

    /// Asks where to save an attachment, then downloads it; a saved file opens.
    fn save_attachment(&mut self, id: String, file: Attachment, cx: &mut Context<Self>) {
        let key = format!("{id}:{}", file.id);
        match self.attachments.get(&key) {
            Some(AttachmentState::Saving) => return,
            Some(AttachmentState::Saved(path)) => return cx.open_with_system(path),
            _ => {}
        }
        let Some(csrf) = self.snapshot.as_ref().map(|state| state.csrf.clone()) else {
            return;
        };
        let filename = Path::new(&file.filename)
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty());
        // Privacy hides the name but keeps a common file type so the file opens with
        // its app; any other suffix could itself be private text.
        let name = match filename {
            Some(name) if !self.settings.privacy => name.to_owned(),
            _ => match filename
                .and_then(|name| Path::new(name).extension())
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase)
                .filter(|extension| PRIVATE_SAVE_TYPES.contains(&extension.as_str()))
            {
                Some(extension) => format!("attachment.{extension}"),
                None => "attachment".to_owned(),
            },
        };
        let prompt = cx.prompt_for_new_path(&download_dir(), Some(&name));
        let api = self.api.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let path = match prompt.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    eprintln!("ATTACHMENT_ERROR {error}");
                    this.update(cx, |inbox, cx| {
                        inbox.attachments.insert(key, AttachmentState::Failed);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let saving = key.clone();
            this.update(cx, |inbox, cx| {
                inbox.attachments.insert(saving, AttachmentState::Saving);
                cx.notify();
            })
            .ok();
            let target = path.clone();
            let saved = executor
                .spawn(async move {
                    let bytes = api.attachment(&csrf, &id, &file)?;
                    write_download(&target, &bytes)?;
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
                })
                .await;
            this.update(cx, |inbox, cx| {
                match &saved {
                    // The file now holds this attachment, so other chips no longer open it.
                    Ok(()) => inbox.attachments.retain(|_, state| {
                        !matches!(state, AttachmentState::Saved(saved) if saved == &path)
                    }),
                    Err(error) => eprintln!("ATTACHMENT_ERROR {error}"),
                }
                inbox.attachments.insert(
                    key,
                    match saved {
                        Ok(()) => AttachmentState::Saved(path),
                        Err(_) => AttachmentState::Failed,
                    },
                );
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Fetches the selected message without changing its read state.

    fn normalize_subject(subject: &str) -> String {
        let mut s = subject.trim();
        loop {
            let lower = s.to_ascii_lowercase();
            if lower.starts_with("re:") {
                s = s[3..].trim_start();
            } else if lower.starts_with("fwd:") {
                s = s[4..].trim_start();
            } else if lower.starts_with("fw:") {
                s = s[3..].trim_start();
            } else {
                break;
            }
        }
        s.to_ascii_lowercase()
    }

    fn older_thread_indices<'a>(snapshot: &'a emc2_gpui_prototype::mail::Snapshot, current: &Summary) -> Vec<usize> {
        let norm_subject = Self::normalize_subject(&current.subject);
        let mut indices: Vec<usize> = snapshot
            .messages
            .iter()
            .enumerate()
            .filter(|(_, other)| {
                if other.id == current.id || other.account_id != current.account_id {
                    return false;
                }
                let current_thread = current
                    .thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty());
                let other_thread = other
                    .thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty());
                let same_conversation = match (current_thread, other_thread) {
                    (Some(a), Some(b)) => a == b,
                    _ => {
                        !norm_subject.is_empty()
                            && Self::normalize_subject(&other.subject) == norm_subject
                    }
                };
                same_conversation && other.date <= current.date
            })
            .map(|(idx, _)| idx)
            .collect();
        indices.sort_by_key(|&idx| snapshot.messages[idx].date);
        indices
    }

    fn sender_context_rail(
        &self,
        message: &Summary,
        account_index: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = theme::palette();
        let hidden = self.settings.privacy;
        let sender_name = if hidden {
            "••••••••".to_owned()
        } else {
            message.sender.clone()
        };
        let sender_addr = if hidden {
            "••••••••@••••".to_owned()
        } else {
            message.address.clone().unwrap_or_default()
        };
        let domain = if hidden {
            None
        } else {
            message
                .address
                .as_deref()
                .and_then(|addr| addr.split_once('@').map(|(_, d)| d.to_owned()))
        };
        let normalized_addr = message
            .address
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let mut total_count = 0usize;
        let mut unread_count = 0usize;
        let mut recent: Vec<(String, String, u64, bool, Option<usize>)> = Vec::new();
        if let Some(snapshot) = &self.snapshot {
            let mut matching: Vec<usize> = snapshot
                .messages
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    !normalized_addr.is_empty()
                        && m.address
                            .as_deref()
                            .is_some_and(|a| a.eq_ignore_ascii_case(&normalized_addr))
                })
                .map(|(i, _)| i)
                .collect();
            matching.sort_by(|&a, &b| snapshot.messages[b].date.cmp(&snapshot.messages[a].date));
            total_count = matching.len();
            unread_count = matching
                .iter()
                .filter(|&&i| snapshot.messages[i].unread)
                .count();
            for msg_idx in matching.into_iter().take(6) {
                let m = &snapshot.messages[msg_idx];
                let row_pos = self.rows.iter().position(|&r| r == msg_idx);
                recent.push((
                    m.id.clone(),
                    if hidden {
                        "••••••••".to_owned()
                    } else {
                        m.subject.clone()
                    },
                    m.date,
                    m.unread,
                    row_pos,
                ));
            }
        }
        div()
            .id("sender-context-rail")
            .w(px(theme::SENDER_RAIL_WIDTH))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(rgb(palette.rule))
            .bg(rgb(palette.pane))
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(theme::META_SIZE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.muted))
                            .child("CONTACT"),
                    )
                    .child(
                        div()
                            .id("close-sender-rail")
                            .size(px(22.))
                            .rounded(px(theme::segment_radius()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|b| b.bg(rgb(palette.control_hover)))
                            .tooltip(|_, cx| cx.new(|_| ControlTooltip("Hide sender info")).into())
                            .child(
                                theme::icon("close")
                                    .size(px(12.))
                                    .text_color(rgb(palette.muted)),
                            )
                            .on_click(cx.listener(|inbox, _, _, cx| {
                                inbox.sender_rail_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .map(theme::surface)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(theme::avatar(
                                sender_name.chars().next().unwrap_or(' ').to_string(),
                                account_index,
                                32.,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_size(px(theme::LABEL_SIZE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(palette.ink))
                                            .text_ellipsis()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(sender_name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(theme::META_SIZE))
                                            .text_color(rgb(palette.muted))
                                            .text_ellipsis()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(sender_addr),
                                    ),
                            ),
                    )
                    .when_some(domain, |card, domain| {
                        card.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .pt_1()
                                .border_t_1()
                                .border_color(rgb(palette.rule))
                                .child(
                                    div()
                                        .font_family(theme::META_FONT)
                                        .text_size(px(theme::META_SIZE))
                                        .text_color(rgb(palette.muted))
                                        .child(domain),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .pt_1()
                            .font_family(theme::META_FONT)
                            .text_size(px(theme::META_SIZE))
                            .text_color(rgb(palette.muted))
                            .child(format!("{total_count} threads"))
                            .when(unread_count > 0, |row| {
                                row.child(
                                    div()
                                        .text_color(rgb(palette.accent))
                                        .child(format!("{unread_count} unread")),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_size(px(theme::META_SIZE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.muted))
                            .child("RECENT THREADS"),
                    )
                    .children(recent.into_iter().enumerate().map(
                        |(idx, (id, subject, date, unread, row_pos))| {
                            let is_current = id == message.id;
                            let date_label = if hidden {
                                String::new()
                            } else {
                                theme::relative_date(date, now_millis())
                            };
                            div()
                                .id(("sender-thread", idx))
                                .relative()
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .pl(px(10.))
                                .pr_2()
                                .py_1p5()
                                .rounded(px(theme::control_radius()))
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .when(is_current, |item| item.bg(rgb(palette.selected)))
                                .when(!is_current && row_pos.is_some(), |item| {
                                    item.cursor_pointer()
                                        .hover(|item| item.bg(theme::hover()))
                                })
                                .when_some(
                                    row_pos.filter(|_| !is_current),
                                    |item, target_row| {
                                        item.on_click(cx.listener(move |inbox, _, _, cx| {
                                            inbox.open_row(target_row, cx);
                                            inbox.reveal_mail_row(
                                                target_row,
                                                ScrollStrategy::Center,
                                            );
                                        }))
                                    },
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .when(unread, |row| {
                                            row.child(
                                                div()
                                                    .size(px(5.))
                                                    .flex_none()
                                                    .rounded_full()
                                                    .bg(rgb(palette.accent)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(theme::PREVIEW_SIZE))
                                                .text_color(rgb(if is_current || unread {
                                                    palette.ink
                                                } else {
                                                    palette.read_ink
                                                }))
                                                .when(is_current || unread, |s| {
                                                    s.font_weight(FontWeight::MEDIUM)
                                                })
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(subject),
                                        ),
                                )
                                .when(!date_label.is_empty(), |item| {
                                    item.child(
                                        div()
                                            .font_family(theme::META_FONT)
                                            .text_size(px(theme::META_SIZE))
                                            .text_color(rgb(palette.muted))
                                            .child(date_label),
                                    )
                                })
                        },
                    )),
            )
    }

    fn sticky_quick_reply_bar(&self, reply_target: &str, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let progress = motion::popover("quick-reply", self.quick_reply_open);
        let reply_ok = self.reply_available(false);
        let forward_ok = self.reply_available(true);
        let recipient_label = if self.settings.privacy {
            "Reply…".to_owned()
        } else {
            format!("Reply to {reply_target}…")
        };
        let has_draft = !self
            .quick_reply_input
            .read(cx)
            .field
            .text
            .trim()
            .is_empty();
        div()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(rgb(palette.rule))
            .bg(rgb(palette.pane))
            .px(px(theme::READER_INSET))
            .py_3()
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(theme::READER_MEASURE))
                    .relative()
                    .when(progress.is_none_or(|t| t < 1.), |container| {
                        container.child(
                            div()
                                .id("quick-reply-collapsed")
                                // Crossfades with the editor growing over it.
                                .when_some(progress, |bar, t| {
                                    bar.absolute().top_0().left_0().opacity(1. - t)
                                })
                                .w_full()
                                .h(px(38.))
                                .px_3()
                                .map(theme::surface)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .when(reply_ok, |bar| {
                                    bar.cursor_pointer()
                                        .tab_index(0)
                                        .focus(theme::focus_ring)
                                        .hover(|b| b.bg(rgb(theme::hover_fill(palette.raised))))
                                        .on_click(cx.listener(|inbox, _, window, cx| {
                                            inbox.quick_reply_open = true;
                                            inbox
                                                .quick_reply_input
                                                .read(cx)
                                                .focus
                                                .focus(window);
                                            cx.notify();
                                        }))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .min_w_0()
                                        .child(
                                            theme::icon("reply")
                                                .size(px(14.))
                                                .text_color(rgb(palette.muted)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(theme::LABEL_SIZE))
                                                .text_color(rgb(palette.muted))
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(recipient_label),
                                        ),
                                )
                                .when(forward_ok, |bar| {
                                    bar.child(
                                        div()
                                            .id("quick-reply-forward")
                                            .tab_index(0)
                                            .border_1()
                                            .border_color(gpui::transparent_black())
                                            .focus(theme::focus_ring)
                                            .px_2()
                                            .h(px(24.))
                                            .rounded(px(theme::segment_radius()))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .cursor_pointer()
                                            .text_size(px(theme::PREVIEW_SIZE))
                                            .text_color(rgb(palette.muted))
                                            .hover(|b| {
                                                b.bg(rgb(palette.control_hover))
                                                    .text_color(rgb(palette.ink))
                                            })
                                            .child(
                                                theme::icon("forward")
                                                    .size(px(12.))
                                                    .text_color(rgb(palette.muted)),
                                            )
                                            .child("Forward")
                                            .on_click(cx.listener(|inbox, _, window, cx| {
                                                cx.stop_propagation();
                                                inbox.compose_from_reader(true, window, cx);
                                            })),
                                    )
                                }),
                        )
                    })
                    .when(progress.is_some(), |container| {
                        container.child(motion::collapse_from(
                            "quick-reply",
                            self.quick_reply_open,
                            38.,
                            || div()
                                .id("quick-reply-expanded")
                                .w_full()
                                .rounded(px(theme::card_radius()))
                                .bg(rgb(palette.raised))
                                .map(theme::outline)
                                .p_3()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .text_size(px(theme::PREVIEW_SIZE))
                                                .text_color(rgb(palette.muted))
                                                .child(
                                                    theme::icon("reply")
                                                        .size(px(13.))
                                                        .text_color(rgb(palette.muted)),
                                                )
                                                .child(if self.settings.privacy {
                                                    "Replying…".to_owned()
                                                } else {
                                                    format!("Replying to {reply_target}")
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .id("quick-reply-popout")
                                                        .tab_index(0)
                                                        .border_1()
                                                        .border_color(gpui::transparent_black())
                                                        .focus(theme::focus_ring)
                                                        .px_2()
                                                        .h(px(22.))
                                                        .rounded(px(theme::segment_radius()))
                                                        .flex()
                                                        .items_center()
                                                        .cursor_pointer()
                                                        .text_size(px(theme::META_SIZE))
                                                        .text_color(rgb(palette.muted))
                                                        .hover(|b| {
                                                            b.bg(rgb(palette.control_hover))
                                                                .text_color(rgb(palette.ink))
                                                        })
                                                        .child("Pop out")
                                                        .on_click(cx.listener(
                                                            |inbox, _, window, cx| {
                                                                inbox.pop_out_quick_reply(
                                                                    window, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .id("quick-reply-close")
                                                        .tab_index(0)
                                                        .border_1()
                                                        .border_color(gpui::transparent_black())
                                                        .focus(theme::focus_ring)
                                                        .size(px(22.))
                                                        .rounded(px(theme::segment_radius()))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(|b| {
                                                            b.bg(rgb(palette.control_hover))
                                                        })
                                                        .child(
                                                            theme::icon("close")
                                                                .size(px(12.))
                                                                .text_color(rgb(palette.muted)),
                                                        )
                                                        .on_click(cx.listener(
                                                            |inbox, _, window, cx| {
                                                                inbox.quick_reply_open = false;
                                                                inbox.focus.focus(window);
                                                                cx.notify();
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("quick-reply-editor-scroll")
                                        .w_full()
                                        .max_h(px(160.))
                                        .overflow_y_scroll()
                                        .child(self.quick_reply_input.clone()),
                                )
                                .when_some(self.quick_reply_quoted_text(), |dock, quoted_text| {
                                    let include_quote = self.quick_reply_include_quote;
                                    let preview_open =
                                        include_quote && self.quick_reply_quote_preview_open;
                                    let preview_body = if self.settings.privacy {
                                        "Quoted message hidden while Privacy Mode is on.".to_owned()
                                    } else {
                                        quoted_text
                                    };
                                    dock.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .pt_1()
                                            .border_t_1()
                                            .border_color(rgb(palette.rule))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                ui::switch(
                                                                    "quick-reply-include-quote",
                                                                    include_quote,
                                                                )
                                                                .on_click(cx.listener(
                                                                    |inbox, _, _, cx| {
                                                                        inbox.quick_reply_include_quote =
                                                                            !inbox.quick_reply_include_quote;
                                                                        if !inbox.quick_reply_include_quote {
                                                                            inbox.quick_reply_quote_preview_open =
                                                                                false;
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(px(theme::META_SIZE))
                                                                    .text_color(rgb(if include_quote {
                                                                        palette.ink
                                                                    } else {
                                                                        palette.muted
                                                                    }))
                                                                    .child(if include_quote {
                                                                        "Include quoted message"
                                                                    } else {
                                                                        "Quoted message excluded"
                                                                    }),
                                                            ),
                                                    )
                                                    .when(include_quote, |row| {
                                                        row.child(
                                                            div()
                                                                .id("quick-reply-quote-preview-toggle")
                                                                .px_2()
                                                                .h(px(22.))
                                                                .rounded(px(theme::segment_radius()))
                                                                .border_1()
                                                                .border_color(gpui::transparent_black())
                                                                .flex()
                                                                .items_center()
                                                                .gap_1()
                                                                .cursor_pointer()
                                                                .tab_index(0)
                                                                .focus(theme::focus_ring)
                                                                .text_size(px(theme::META_SIZE))
                                                                .text_color(rgb(palette.muted))
                                                                .hover(|b| {
                                                                    b.bg(rgb(palette.control_hover))
                                                                        .text_color(rgb(palette.ink))
                                                                })
                                                                .child(if preview_open {
                                                                    "Hide quote"
                                                                } else {
                                                                    "Show quote"
                                                                })
                                                                .child(ui::disclosure_chevron(
                                                                    "quick-reply-quote-disclosure",
                                                                    preview_open,
                                                                    palette.muted,
                                                                ))
                                                                .on_click(cx.listener(
                                                                    |inbox, _, _, cx| {
                                                                        inbox.quick_reply_quote_preview_open =
                                                                            !inbox.quick_reply_quote_preview_open;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                    }),
                                            )
                                            .reveal("quick-reply-quote", preview_open, 6., |col| {
                                                let lines = preview_body
                                                    .lines()
                                                    .map(|line| {
                                                        div()
                                                            .w_full()
                                                            .text_size(px(theme::META_SIZE))
                                                            .line_height(px(theme::META_SIZE * 1.45))
                                                            .text_color(rgb(palette.muted))
                                                            .child(if line.is_empty() {
                                                                " ".to_owned()
                                                            } else {
                                                                line.to_owned()
                                                            })
                                                    })
                                                    .collect::<Vec<_>>();
                                                col.child(
                                                    div()
                                                        .w_full()
                                                        .rounded(px(theme::control_radius()))
                                                        .bg(rgb(palette.soft))
                                                        .border_l_2()
                                                        .border_color(rgb(palette.quiet_border))
                                                        .px_2p5()
                                                        .py_2()
                                                        .child(
                                                            div()
                                                                .id("quick-reply-quote-preview-scroll")
                                                                .w_full()
                                                                .max_h(px(108.))
                                                                .overflow_y_scroll()
                                                                .child(
                                                                    div()
                                                                        .w_full()
                                                                        .flex()
                                                                        .flex_col()
                                                                        .children(lines),
                                                                ),
                                                        ),
                                                )
                                            }),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .pt_1()
                                        .child(
                                            div()
                                                .id("quick-reply-discard")
                                                .tab_index(0)
                                                .border_1()
                                                .border_color(gpui::transparent_black())
                                                .focus(theme::focus_ring)
                                                .px_2p5()
                                                .h(px(28.))
                                                .rounded(px(theme::control_radius()))
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .text_size(px(theme::PREVIEW_SIZE))
                                                .text_color(rgb(palette.muted))
                                                .hover(|b| {
                                                    b.bg(rgb(palette.control_hover))
                                                        .text_color(rgb(palette.ink))
                                                })
                                                .child("Discard")
                                                .on_click(cx.listener(|inbox, _, window, cx| {
                                                    inbox.discard_quick_reply(window, cx);
                                                })),
                                        )
                                        .when(self.reply_has_signature(), |row| {
                                            row.child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .px_2()
                                                    .truncate()
                                                    .text_align(gpui::TextAlign::Right)
                                                    .text_size(px(theme::META_SIZE))
                                                    .text_color(rgb(palette.muted))
                                                    .child("Sends with your signature"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id("quick-reply-send")
                                                .tab_index(0)
                                                .border_1()
                                                .border_color(gpui::transparent_black())
                                                .focus(theme::focus_ring)
                                                .px_3()
                                                .h(px(28.))
                                                .rounded(px(theme::control_radius()))
                                                .flex()
                                                .items_center()
                                                .text_size(px(theme::PREVIEW_SIZE))
                                                .font_weight(FontWeight::MEDIUM)
                                                .when(has_draft && reply_ok, |btn| {
                                                    btn.cursor_pointer()
                                                        .bg(rgb(palette.primary))
                                                        .text_color(rgb(palette.primary_ink))
                                                        .hover(|b| {
                                                            b.bg(rgb(palette.primary_hover))
                                                        })
                                                        .on_click(cx.listener(
                                                            |inbox, _, window, cx| {
                                                                inbox.send_quick_reply(window, cx);
                                                            },
                                                        ))
                                                })
                                                .when(!(has_draft && reply_ok), |btn| {
                                                    btn.bg(rgb(palette.soft))
                                                        .text_color(rgb(palette.control_disabled))
                                                })
                                                .child("Send"),
                                        ),
                                ),
                        ))
                    }),
            )
    }

    /// Width left for the reader beside the message list, or on its own.
    pub(crate) fn reader_width(&self, list_width: Option<Pixels>, window: &Window) -> Pixels {
        let list = list_width.map_or(px(0.), |list| list + px(theme::SPLITTER_WIDTH));
        self.working_width(window) - list
    }

    pub(crate) fn reader(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Div {
        let show_rail = self.sender_rail_open && self.sender_rail_fits;
        let rail = motion::panel("sender-rail", show_rail);
        let palette = theme::palette();
        let mut quick_reply_sender: Option<String> = None;
        let mut rail_element: Option<gpui::Stateful<Div>> = None;
        let content = match (self.open, &self.snapshot) {
            (Some(row), Some(snapshot)) => {
                let message = &snapshot.messages[self.rows[row]];
                let account_index = snapshot
                    .accounts
                    .iter()
                    .position(|account| account.id == message.account_id)
                    .unwrap_or(0);
                if rail.is_some() {
                    rail_element = Some(self.sender_context_rail(message, account_index, cx));
                }
                let older_indices = Self::older_thread_indices(snapshot, message);
                let body = self.body.as_ref();
                if body.is_some() && self.preview {
                    let reply_to = message
                        .reply_to
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let from_addr = message
                        .address
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let target = match (reply_to, from_addr) {
                        (Some(rt), Some(from)) if !rt.eq_ignore_ascii_case(from) => rt.to_owned(),
                        (Some(rt), None) => rt.to_owned(),
                        _ => message.sender.clone(),
                    };
                    quick_reply_sender = Some(target);
                }
                let paper = self.paper && theme::is_dark();
                let content = body.map(|body| {
                    reader::content(
                        body,
                        &self.images,
                        if paper {
                            theme::LIGHT
                        } else {
                            theme::palette()
                        },
                    )
                });
                let tab_label = if message.inbox_tab.is_empty() {
                    "Primary"
                } else {
                    message.inbox_tab.as_str()
                };
                div()
                    .w_full()
                    .max_w(px(theme::READER_MEASURE))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .pb_1()
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(theme::SUBJECT_SIZE))
                                            .line_height(relative(1.25))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(palette.ink))
                                            .child(
                                                body.map(|body| body.subject.clone())
                                                    .unwrap_or_else(|| {
                                                        if self.settings.privacy {
                                                            "••••••••".to_owned()
                                                        } else {
                                                            message.subject.clone()
                                                        }
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded(px(theme::segment_radius()))
                                            .bg(rgb(palette.soft))
                                            .font_family(theme::META_FONT)
                                            .text_size(px(theme::META_SIZE))
                                            .text_color(rgb(palette.muted))
                                            .child(tab_label.to_owned()),
                                    )
                                    .when(!older_indices.is_empty(), |meta| {
                                        meta.child(
                                            div()
                                                .font_family(theme::META_FONT)
                                                .text_size(px(theme::META_SIZE))
                                                .text_color(rgb(palette.muted))
                                                .child(format!(
                                                    "{} messages in thread",
                                                    older_indices.len() + 1
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .children(older_indices.into_iter().enumerate().map(|(idx, msg_idx)| {
                        let older = &snapshot.messages[msg_idx];
                        let older_id = older.id.clone();
                        let expanded = self.expanded_thread_messages.contains(&older_id);
                        let reveal_key = format!("thread:{older_id}");
                        let older_sender = if self.settings.privacy {
                            "••••••••".to_owned()
                        } else {
                            older.sender.clone()
                        };
                        let older_preview = if self.settings.privacy {
                            "••••••••".to_owned()
                        } else {
                            older.preview.clone()
                        };
                        let older_date = if self.settings.privacy {
                            String::new()
                        } else {
                            theme::relative_date(older.date, now_millis())
                        };
                        div()
                            .id(("older-thread-card", idx))
                            .w_full()
                            .map(theme::surface)
                            .px_4()
                            .py_2p5()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .tab_index(0)
                            .focus(theme::focus_ring)
                            .cursor_pointer()
                            .hover(|card| card.border_color(rgb(palette.quiet_border)))
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                if !inbox.expanded_thread_messages.remove(&older_id) {
                                    inbox.expanded_thread_messages.insert(older_id.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(theme::avatar(
                                        older_sender.chars().next().unwrap_or(' ').to_string(),
                                        account_index,
                                        22.,
                                    ))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(px(theme::LABEL_SIZE))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(palette.ink))
                                            .child(older_sender),
                                    )
                                    .when(!expanded, |row| {
                                        row.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(theme::PREVIEW_SIZE))
                                                .text_color(rgb(palette.muted))
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(older_preview.clone()),
                                        )
                                    })
                                    .when(expanded, |row| row.child(div().flex_1()))
                                    .when(!older_date.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .flex_none()
                                                .font_family(theme::META_FONT)
                                                .text_size(px(theme::META_SIZE))
                                                .text_color(rgb(palette.muted))
                                                .child(older_date),
                                        )
                                    }),
                            )
                            .reveal(&reveal_key, expanded, 8., |card| {
                                card.child(
                                    div()
                                        .pt_2()
                                        .border_t_1()
                                        .border_color(rgb(palette.rule))
                                        .text_size(px(theme::LABEL_SIZE))
                                        .line_height(relative(1.55))
                                        .text_color(rgb(palette.body_ink))
                                        .child(older_preview),
                                )
                            })
                    }))
                    .child(
                        div()
                            .w_full()
                            .map(theme::surface)
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .pb_3()
                                    .border_b_1()
                                    .border_color(rgb(palette.rule))
                                    .when_some(body, |header, body| {
                                        header
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap_2p5()
                                                    .child(theme::avatar(
                                                        body.sender
                                                            .chars()
                                                            .next()
                                                            .unwrap_or(' ')
                                                            .to_string(),
                                                        account_index,
                                                        28.,
                                                    ))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .flex()
                                                            .flex_col()
                                                            .gap_0p5()
                                                            .text_size(px(theme::LABEL_SIZE))
                                                            .child(
                                                                div()
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .text_color(rgb(palette.ink))
                                                                    .text_ellipsis()
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .child(body.sender.clone()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_color(rgb(palette.muted))
                                                                    .text_size(px(theme::PREVIEW_SIZE))
                                                                    .text_ellipsis()
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .child(body.address.clone()),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_none()
                                                            .flex_wrap()
                                                            .items_center()
                                                            .gap_0p5()
                                                            .when(!self.settings.privacy, |actions| {
                                                                actions.child(
                                                                    div()
                                                                        .flex_none()
                                                                        .mr_1p5()
                                                                        .font_family(theme::META_FONT)
                                                                        .text_size(px(theme::META_SIZE))
                                                                        .text_color(rgb(palette.muted))
                                                                        .child(mail_date::full_date(
                                                                            message.date,
                                                                        )),
                                                                )
                                                            })
                                                            .when(self.preview, |actions| {
                                                                actions.children(
                                                                    self.reader_heading(
                                                                        row, message, cx,
                                                                    ),
                                                                )
                                                            })
                                                            .when(
                                                                theme::is_dark()
                                                                    && !body.nodes.is_empty(),
                                                                |actions| {
                                                                    actions.child(
                                                                        toolbar_toggle(
                                                                            "reader-paper",
                                                                            "paper",
                                                                            if paper {
                                                                                "Use dark background"
                                                                            } else {
                                                                                "Use light background"
                                                                            },
                                                                            &self.paper_focus,
                                                                            paper,
                                                                        )
                                                                        .on_click(cx.listener(
                                                                            |inbox, _, _, cx| {
                                                                                inbox.paper =
                                                                                    !inbox.paper;
                                                                                cx.notify();
                                                                            },
                                                                        )),
                                                                    )
                                                                },
                                                            ),
                                                    ),
                                            )
                                            .when_some(
                                                message
                                                    .to
                                                    .as_deref()
                                                    .filter(|to| !to.trim().is_empty()),
                                                |header, to| {
                                                    header.child(
                                                        div()
                                                            .pl(px(38.))
                                                            .text_color(rgb(palette.muted))
                                                            .font_family(theme::META_FONT)
                                                            .text_size(px(theme::META_SIZE))
                                                            .text_ellipsis()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .child(if self.settings.privacy {
                                                                "To ••••••••".to_owned()
                                                            } else {
                                                                format!("To {to}")
                                                            }),
                                                    )
                                                },
                                            )
                                    }),
                            )
                            .when_some(content, |this, (element, _)| {
                                this.child(div().min_w_0().child(if paper {
                                    div()
                                        .p(px(theme::PAPER_INSET))
                                        .rounded(px(theme::primary_radius()))
                                        .bg(rgb(theme::LIGHT.raised))
                                        .border_1()
                                        .border_color(rgb(theme::DARK.quiet_border))
                                        .child(element)
                                } else {
                                    div().child(element)
                                }))
                            })
                            .when(body.is_some() && !message.attachments.is_empty(), |this| {
                                this.child(self.attachment_list(message, cx))
                            })
                            .when(self.body.is_none(), |this| {
                                this.child(match &self.body_error {
                                    Some(error) => div()
                                        .text_color(rgb(palette.muted))
                                        .child(error.clone()),
                                    None => ui::skeleton_text(&message.id),
                                })
                            }),
                    )
            }
            _ => ui::empty_state(
                "inbox",
                "No message selected",
                "Open a message from the list to read it here.",
            ),
        };
        let has_open_message = self.open.is_some() && self.snapshot.is_some();
        let main_column = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(if has_open_message {
                div()
                    .id("reader")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.reader_scroll)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_4()
                    .p(px(theme::READER_INSET))
                    .child(content.flex_none())
            } else {
                div()
                    .id("reader")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(content)
            })
            .when_some(quick_reply_sender, |col, sender| {
                col.child(self.sticky_quick_reply_bar(&sender, cx))
            });
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .child(main_column)
            .when_some(rail_element.zip(rail), |pane, (element, t)| {
                // The message reflows once. Only the rail itself moves, and
                // while it leaves it no longer takes part in the layout.
                pane.relative().child(
                    div()
                        .h_full()
                        .flex_none()
                        .w(px(theme::SENDER_RAIL_WIDTH))
                        .opacity(t)
                        .map(|slot| {
                            let shift = motion::travel(16., t);
                            if show_rail {
                                slot.relative().left(px(shift))
                            } else {
                                slot.absolute().top_0().right(px(-shift))
                            }
                        })
                        .child(element)
                        .inert(!show_rail),
                )
            })
    }
}
