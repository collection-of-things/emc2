use super::*;
use emc2_gpui_prototype::compose::{Content, Draft, DraftSummary, Outbox};

#[derive(Default)]
pub struct Composer {
    account: String,
    fields: [String; 3],
    active: usize,
    draft: Option<Draft>,
    drafts: Vec<DraftSummary>,
    outbox: Vec<Outbox>,
    busy: bool,
    blocked: bool,
    status: String,
}

impl Composer {
    fn content(&self) -> Content {
        Content {
            to: self.fields[0]
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect(),
            subject: self.fields[1].clone(),
            body: self.fields[2].clone(),
        }
    }

    fn dirty(&self) -> bool {
        let content = self.content();
        self.draft.as_ref().map_or_else(
            || content != Content::default(),
            |draft| draft.content != content,
        )
    }
}

impl Inbox {
    pub fn show_composer(&mut self, cx: &mut Context<Self>) {
        if !self.preview || self.setup.is_some() || self.composer.is_some() {
            return;
        }
        let Some(account) = self
            .snapshot
            .as_ref()
            .and_then(|state| state.accounts.first())
        else {
            return;
        };
        self.composer = Some(Composer {
            account: account.id.clone(),
            ..Default::default()
        });
        self.refresh_composer(cx);
    }

    fn refresh_composer(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.composer else {
            return;
        };
        if form.busy {
            return;
        }
        let account = form.account.clone();
        let api = self.api.clone();
        form.busy = true;
        let work = cx
            .background_executor()
            .spawn(async move { (api.drafts(&account), api.outbox()) });
        cx.spawn(async move |this, cx| {
            let (drafts, outbox) = work.await;
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                match drafts {
                    Ok(drafts) => form.drafts = drafts,
                    Err(error) => form.status = format!("Draft list unavailable: {error}"),
                }
                match outbox {
                    Ok(outbox) => form.outbox = outbox,
                    Err(error) => form.status = format!("Outbox unavailable: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn recover_draft(&mut self, id: String, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        if form.busy || form.dirty() {
            return;
        }
        let account = form.account.clone();
        let api = self.api.clone();
        form.busy = true;
        let work = cx
            .background_executor()
            .spawn(async move { api.open_draft(&account, &id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                match result {
                    Ok(draft) if draft.is_plain() && draft.account_id == form.account => {
                        form.fields = [
                            draft.content.to.join(", "),
                            draft.content.subject.clone(),
                            draft.content.body.clone(),
                        ];
                        form.blocked = draft.send_unknown;
                        form.status = if form.blocked {
                            "Delivery unknown — do not resend"
                        } else {
                            "Saved draft opened"
                        }
                        .into();
                        form.draft = Some(draft);
                    }
                    Ok(_) => {
                        form.status =
                            "This draft uses fields unsupported in the preview. It was not changed."
                                .into()
                    }
                    Err(error) => form.status = format!("Could not open draft: {error}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save_composer(&mut self, queue: bool, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        if form.busy || form.blocked {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let csrf = snapshot.csrf.clone();
        let content = form.content();
        if queue && (content.to.is_empty() || content.body.is_empty()) {
            form.status = "Add a recipient and message before sending.".into();
            cx.notify();
            return;
        }
        let account = form.account.clone();
        let draft = form.draft.clone();
        let api = self.api.clone();
        form.busy = true;
        let work = cx.background_executor().spawn(async move {
            let draft = match draft {
                Some(draft) if draft.content == content => Ok(draft),
                prior => api.save_draft(&csrf, &account, prior.as_ref(), &content),
            }?;
            if draft.account_id != account
                || draft.send_unknown
                || !draft.is_plain()
                || draft.content != content
            {
                return Err(
                    "The saved draft does not match this editor. Review Drafts and Outbox.".into(),
                );
            }
            let delivery = queue.then(|| api.queue_draft(&csrf, &draft));
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((draft, delivery))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                match result {
                    Ok((draft, delivery)) => {
                        form.draft = Some(draft);
                        form.status = match delivery {
                            None => "Draft saved".into(),
                            Some(Ok(())) => {
                                form.fields = Default::default();
                                form.draft = None;
                                "Queued. Check Outbox for delivery.".into()
                            }
                            Some(Err(error)) => {
                                form.blocked = true;
                                format!("Queue not confirmed: {error}. Review Outbox before another send.")
                            }
                        };
                    }
                    Err(error) => {
                        form.blocked = true;
                        form.status = format!("Save not confirmed: {error}. Copy your text before closing and review Drafts.");
                    }
                }
                inbox.refresh_composer(cx);
            }).ok();
        }).detach();
        cx.notify();
    }

    fn close_composer(&mut self, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        if form.busy {
            return;
        }
        if form.dirty() && !form.blocked {
            form.status = "Save your draft before closing.".into();
        } else {
            self.composer = None;
        }
        cx.notify();
    }

    pub fn compose_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        let key = &event.keystroke;
        if key.key == "escape" {
            self.close_composer(cx);
        } else if key.modifiers.control && key.key == "s" {
            self.save_composer(false, cx);
        } else if !form.busy {
            let index = form.active;
            let value = &mut form.fields[index];
            match key.key.as_str() {
                "tab" => form.active = (index + if key.modifiers.shift { 2 } else { 1 }) % 3,
                "a" if key.modifiers.control && !form.blocked => value.clear(),
                "c" if key.modifiers.control => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.clone()))
                }
                "backspace" if !form.blocked => {
                    value.pop();
                }
                _ if !form.blocked => {
                    let text = match key.key.as_str() {
                        "v" if key.modifiers.control => {
                            cx.read_from_clipboard().and_then(|item| item.text())
                        }
                        "enter" if index == 2 => Some("\n".into()),
                        _ => key.key_char.clone().or_else(|| {
                            (key.key == "space" && !key.modifiers.modified()).then(|| " ".into())
                        }),
                    };
                    if let Some(text) = text {
                        let limit: usize = [10_000, 998, 100_000][index];
                        value.extend(
                            text.chars()
                                .filter(|c| !c.is_control() || index == 2 && *c == '\n')
                                .take(limit.saturating_sub(value.chars().count())),
                        );
                    }
                }
                _ => {}
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn compose_pane(&self, cx: &mut Context<Self>) -> Div {
        let form = self.composer.as_ref().unwrap();
        let privacy = self.settings.privacy;
        let mut panel = div()
            .id("compose-pane")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("New synthetic email"),
            )
            .child(
                div().flex().flex_wrap().gap_2().children(
                    self.snapshot
                        .iter()
                        .flat_map(|state| state.accounts.iter())
                        .map(|account| {
                            let id = account.id.clone();
                            let label = if privacy {
                                "••••••••".into()
                            } else {
                                account.email.clone()
                            };
                            div()
                                .id(gpui::SharedString::from(format!("sender-account-{id}")))
                                .px_2()
                                .py_1()
                                .border_1()
                                .border_color(rgb(if id == form.account { ACCENT } else { RULE }))
                                .child(label)
                                .on_click(cx.listener(move |inbox, _, _, cx| {
                                    let form = inbox.composer.as_mut().unwrap();
                                    if !form.busy && !form.dirty() && form.account != id {
                                        *form = Composer {
                                            account: id.clone(),
                                            ..Default::default()
                                        };
                                        inbox.refresh_composer(cx);
                                    }
                                }))
                        }),
                ),
            )
            .children(
                ["To (comma-separated)", "Subject", "Message"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| {
                        let text = if privacy && !form.fields[index].is_empty() {
                            "••••••••".to_owned()
                        } else {
                            form.fields[index].clone()
                        };
                        div().mt_2().child(label).child(
                            div()
                                .id(("compose-field", index))
                                .min_h(px(if index == 2 { 124. } else { 32. }))
                                .px_2()
                                .py_1()
                                .border_1()
                                .border_color(rgb(if index == form.active { ACCENT } else { RULE }))
                                .child(text)
                                .on_click(cx.listener(move |inbox, _, window, cx| {
                                    inbox.composer.as_mut().unwrap().active = index;
                                    inbox.focus.focus(window);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .mt_3()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(!form.busy && !form.blocked, |row| {
                        row.child(control("save-draft", "Save draft").on_click(
                            cx.listener(|inbox, _, _, cx| inbox.save_composer(false, cx)),
                        ))
                        .child(
                            control("queue-draft", "Queue send").on_click(
                                cx.listener(|inbox, _, _, cx| inbox.save_composer(true, cx)),
                            ),
                        )
                    })
                    .when(!form.busy && !form.dirty() && form.draft.is_some(), |row| {
                        row.child(control("new-draft", "New draft").on_click(cx.listener(
                            |inbox, _, _, cx| {
                                let form = inbox.composer.as_mut().unwrap();
                                if form.busy || form.dirty() {
                                    return;
                                }
                                form.fields = Default::default();
                                form.draft = None;
                                form.blocked = false;
                                form.status.clear();
                                cx.notify();
                            },
                        )))
                    })
                    .child(
                        control("close-composer", "Close")
                            .on_click(cx.listener(|inbox, _, _, cx| inbox.close_composer(cx))),
                    ),
            )
            .child(div().mt_2().child(if form.busy {
                "Working…".into()
            } else {
                form.status.clone()
            }));
        panel = panel.child(
            div()
                .mt_4()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Saved drafts"),
        );
        for (index, draft) in form.drafts.iter().enumerate() {
            let id = draft.id.clone();
            let label = if privacy {
                "Private draft"
            } else if draft.subject.is_empty() {
                "(No subject)"
            } else {
                draft.subject.as_str()
            };
            panel = panel.child(
                div()
                    .id(("saved-draft", index))
                    .py_1()
                    .cursor_pointer()
                    .child(label.to_owned())
                    .on_click(
                        cx.listener(move |inbox, _, _, cx| inbox.recover_draft(id.clone(), cx)),
                    ),
            );
        }
        panel = panel
            .child(
                div().mt_4().flex().gap_2().child("Outbox").child(
                    control("refresh-outbox", "Refresh")
                        .on_click(cx.listener(|inbox, _, _, cx| inbox.refresh_composer(cx))),
                ),
            )
            .children(form.outbox.iter().rev().map(|entry| {
                div()
                    .py_1()
                    .child(format!(
                        "{} · {}",
                        entry.state.label(),
                        entry.id.chars().take(8).collect::<String>()
                    ))
                    .when_some(entry.warning.as_ref(), |row, warning| {
                        row.child(div().text_color(rgb(MUTED)).child(warning.clone()))
                    })
            }));
        div().flex_1().min_w_0().bg(rgb(PANE)).child(panel)
    }
}
