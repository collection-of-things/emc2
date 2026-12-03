use super::*;
use emc2_gpui_prototype::compose::{
    Caret, CaretMove, Content, Draft, DraftSummary, Outbox, draft_outbox_status, insert_field_text,
};

#[derive(Default)]
pub struct Composer {
    account: String,
    fields: [String; 3],
    draft: Option<Draft>,
    drafts: Vec<DraftSummary>,
    outbox: Vec<Outbox>,
    busy: bool,
    blocked: bool,
    status: String,
    selection: Option<usize>,
    last_field: usize,
    carets: [Caret; 3],
}

pub(super) fn compose_button(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    control(id, label)
        .tab_index(0)
        .focus(|button| button.border_color(rgb(ACCENT)))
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
    pub fn show_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.compose_fields[0].focus(window);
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
        let work = cx.background_executor().spawn(async move {
            let draft = api.open_draft(&account, &id)?;
            let outbox = api.outbox()?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((draft, outbox))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                match result {
                    Ok((draft, outbox)) if draft.is_plain() && draft.account_id == form.account => {
                        form.fields = [
                            draft.content.to.join(", "),
                            draft.content.subject.clone(),
                            draft.content.body.clone(),
                        ];
                        form.selection = None;
                        form.carets = Default::default();
                        let status = draft_outbox_status(&draft, &outbox);
                        form.blocked = status.is_some();
                        form.status = status.unwrap_or("Saved draft opened").into();
                        form.outbox = outbox;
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
                                form.selection = None;
                                form.carets = Default::default();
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

    fn close_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        if form.busy {
            return;
        }
        if form.dirty() && !form.blocked {
            form.status = "Save your draft before closing.".into();
        } else {
            self.composer = None;
            self.focus.focus(window);
        }
        cx.notify();
    }

    pub fn compose_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self.composer.as_mut().unwrap();
        let key = &event.keystroke;
        if key.key == "escape" {
            self.close_composer(window, cx);
        } else if key.modifiers.control && key.key == "s" {
            self.save_composer(false, cx);
        } else if !form.busy
            && let Some(index) = self
                .compose_fields
                .iter()
                .position(|field| field.is_focused(window))
        {
            form.last_field = index;
            let value = &mut form.fields[index];
            match key.key.as_str() {
                "a" if key.modifiers.control => form.selection = Some(index),
                "c" if key.modifiers.control => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.clone()))
                }
                "backspace" if !form.blocked => {
                    form.carets[index].backspace(value, form.selection.take() == Some(index));
                }
                "left" | "right" | "home" | "end" => {
                    let movement = match key.key.as_str() {
                        "left" => CaretMove::Left,
                        "right" => CaretMove::Right,
                        "home" => CaretMove::Home,
                        _ => CaretMove::End,
                    };
                    form.carets[index].move_to(
                        value,
                        movement,
                        form.selection.take() == Some(index),
                    );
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
                        if insert_field_text(
                            value,
                            &mut form.carets[index],
                            &text,
                            limit,
                            index == 2,
                            form.selection == Some(index),
                        ) {
                            form.selection = None;
                        }
                    }
                }
                _ => {}
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn leave_compose_field(&mut self, window: &Window) {
        if let Some(form) = &mut self.composer {
            if let Some(index) = self
                .compose_fields
                .iter()
                .position(|field| field.is_focused(window))
            {
                form.last_field = index;
            }
            form.selection = None;
        }
    }

    pub fn compose_pane(&self, window: &Window, cx: &mut Context<Self>) -> Div {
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
                                .tab_index(0)
                                .focus(|button| button.bg(rgb(SELECTED)).border_color(rgb(ACCENT)))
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
                        let mut text = if privacy && !form.fields[index].is_empty() {
                            "••••••••".to_owned()
                        } else {
                            form.fields[index].clone()
                        };
                        if !privacy
                            && !form.blocked
                            && form.selection != Some(index)
                            && self.compose_fields[index].is_focused(window)
                        {
                            let offset = form.carets[index].offset(&text);
                            text.insert(offset, '│');
                        }
                        div().mt_2().child(label).child(
                            div()
                                .id(("compose-field", index))
                                .min_h(px(if index == 2 { 124. } else { 32. }))
                                .px_2()
                                .py_1()
                                .border_1()
                                .track_focus(&self.compose_fields[index])
                                .border_color(rgb(RULE))
                                .focus(|field| field.border_color(rgb(ACCENT)))
                                .child(
                                    div()
                                        .when(form.selection == Some(index), |text| {
                                            text.bg(rgb(0x202841))
                                        })
                                        .child(text),
                                )
                                .on_click(cx.listener(move |inbox, _, window, cx| {
                                    let form = inbox.composer.as_mut().unwrap();
                                    form.last_field = index;
                                    form.selection = None;
                                    inbox.compose_fields[index].focus(window);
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
                        row.child(
                            compose_button("save-draft", "Save draft").on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    let index = inbox.composer.as_ref().unwrap().last_field;
                                    inbox.compose_fields[index].focus(window);
                                    inbox.save_composer(false, cx);
                                },
                            )),
                        )
                        .child(
                            compose_button("queue-draft", "Queue send").on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    let index = inbox.composer.as_ref().unwrap().last_field;
                                    inbox.compose_fields[index].focus(window);
                                    inbox.save_composer(true, cx);
                                },
                            )),
                        )
                    })
                    .when(!form.busy && !form.dirty() && form.draft.is_some(), |row| {
                        row.child(
                            compose_button("new-draft", "New draft").on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    let form = inbox.composer.as_mut().unwrap();
                                    if form.busy || form.dirty() {
                                        return;
                                    }
                                    form.fields = Default::default();
                                    form.last_field = 0;
                                    form.selection = None;
                                    form.carets = Default::default();
                                    form.draft = None;
                                    form.blocked = false;
                                    form.status.clear();
                                    inbox.compose_fields[0].focus(window);
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .child(compose_button("close-composer", "Close").on_click(
                        cx.listener(|inbox, _, window, cx| inbox.close_composer(window, cx)),
                    )),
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
        for draft in &form.drafts {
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
                    .id(gpui::SharedString::from(format!("saved-draft-{id}")))
                    .py_1()
                    .tab_index(0)
                    .focus(|button| button.bg(rgb(SELECTED)))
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
                    compose_button("refresh-outbox", "Refresh")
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
