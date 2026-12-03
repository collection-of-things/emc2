use super::*;
use emc2_gpui_prototype::compose::{Content, Draft, DraftSummary, Outbox, draft_outbox_status};

#[derive(Default)]
pub struct Composer {
    account: String,
    draft: Option<Draft>,
    drafts: Vec<DraftSummary>,
    outbox: Vec<Outbox>,
    busy: bool,
    blocked: bool,
    status: String,
    last_field: usize,
}

pub(super) fn compose_button(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    control(id, label)
        .tab_index(0)
        .focus(|button| button.border_color(rgb(ACCENT)))
}

impl Composer {
    fn content(fields: &[gpui::Entity<compose_input::ComposeInput>; 3], cx: &App) -> Content {
        Content {
            to: fields[0]
                .read(cx)
                .field
                .committed()
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect(),
            subject: fields[1].read(cx).field.committed().to_owned(),
            body: fields[2].read(cx).field.committed().to_owned(),
        }
    }

    fn dirty(&self, fields: &[gpui::Entity<compose_input::ComposeInput>; 3], cx: &App) -> bool {
        let content = Self::content(fields, cx);
        self.draft.as_ref().map_or_else(
            || content != Content::default(),
            |draft| draft.content != content,
        )
    }
}

impl Inbox {
    fn compose_is_composing(&self, window: &Window, cx: &App) -> bool {
        self.compose_inputs
            .iter()
            .map(|input| input.read(cx))
            .find(|input| input.focus.is_focused(window))
            .is_some_and(|input| input.field.is_composing())
    }

    fn set_compose_text(&self, values: [String; 3], cx: &mut Context<Self>) {
        for (field, value) in self.compose_inputs.iter().zip(values) {
            field.update(cx, |field, cx| field.set_text(value, cx));
        }
    }

    pub(super) fn compose_editable(&self) -> bool {
        self.composer
            .as_ref()
            .is_some_and(|form| !form.busy && !form.blocked)
    }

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
        self.set_compose_text(Default::default(), cx);
        self.compose_inputs[0].read(cx).focus.focus(window);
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
        if form.busy || form.dirty(&self.compose_inputs, cx) {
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
                        let fields = [
                            draft.content.to.join(", "),
                            draft.content.subject.clone(),
                            draft.content.body.clone(),
                        ];
                        let status = draft_outbox_status(&draft, &outbox);
                        form.blocked = status.is_some();
                        form.status = status.unwrap_or("Saved draft opened").into();
                        form.outbox = outbox;
                        form.draft = Some(draft);
                        inbox.set_compose_text(fields, cx);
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

    fn save_composer(&mut self, queue: bool, window: &Window, cx: &mut Context<Self>) {
        if self.compose_is_composing(window, cx) {
            cx.notify();
            return;
        }
        let form = self.composer.as_mut().unwrap();
        if form.busy || form.blocked {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let csrf = snapshot.csrf.clone();
        let content = Composer::content(&self.compose_inputs, cx);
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
                                form.draft = None;
                                "Queued. Check Outbox for delivery.".into()
                            }
                            Some(Err(error)) => {
                                form.blocked = true;
                                format!("Queue not confirmed: {error}. Review Outbox before another send.")
                            }
                        };
                        if form.draft.is_none() {
                            inbox.set_compose_text(Default::default(), cx);
                        }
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
        if form.dirty(&self.compose_inputs, cx) && !form.blocked {
            form.status = "Save your draft before closing.".into();
        } else {
            self.composer = None;
            self.focus.focus(window);
        }
        cx.notify();
    }

    pub fn compose_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            self.close_composer(window, cx);
            cx.stop_propagation();
        } else if event.keystroke.modifiers.control && event.keystroke.key == "s" {
            self.save_composer(false, window, cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn compose_field_focused(&mut self, index: usize) {
        if let Some(form) = &mut self.composer {
            form.last_field = index;
        }
    }

    pub fn compose_pane(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let form = self.composer.as_ref().unwrap();
        let privacy = self.settings.privacy;
        let composing = self.compose_is_composing(window, cx);
        let mut panel = div()
            .id("compose-pane")
            .w_full()
            .h_full()
            .max_w(px(theme::COMPOSE_WIDTH))
            .max_h(px(theme::COMPOSE_HEIGHT))
            .rounded(px(theme::DIALOG_RADIUS))
            .bg(rgb(theme::RAISED))
            .border_1()
            .border_color(rgb(RULE))
            .overflow_y_scroll()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .pb_2()
                    .mb_2()
                    .border_b_1()
                    .border_color(rgb(RULE))
                    .child("New message"),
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
                                    if !form.busy
                                        && !form.dirty(&inbox.compose_inputs, cx)
                                        && form.account != id
                                    {
                                        *form = Composer {
                                            account: id.clone(),
                                            ..Default::default()
                                        };
                                        inbox.set_compose_text(Default::default(), cx);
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
                        div()
                            .mt_2()
                            .flex()
                            .gap_2()
                            .items_start()
                            .child(
                                div()
                                    .w(px(theme::COMPOSE_LABEL_WIDTH))
                                    .flex_none()
                                    .pt_2()
                                    .text_size(px(theme::LABEL_SIZE))
                                    .text_color(rgb(MUTED))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.compose_inputs[index].clone()),
                            )
                    }),
            )
            .child(
                div()
                    .mt_3()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(composing, |row| {
                        row.children(["Save draft", "Queue send"].map(|label| {
                            div()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(RULE))
                                .text_color(rgb(MUTED))
                                .opacity(0.65)
                                .child(label)
                        }))
                    })
                    .when(!composing && !form.busy && !form.blocked, |row| {
                        row.child(
                            compose_button("save-draft", "Save draft").on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    let index = inbox.composer.as_ref().unwrap().last_field;
                                    inbox.compose_inputs[index].read(cx).focus.focus(window);
                                    inbox.save_composer(false, window, cx);
                                },
                            )),
                        )
                        .child(
                            theme::mark(compose_button("queue-draft", "Queue send"))
                                .bg(rgb(theme::PRIMARY))
                                .text_color(rgb(theme::PRIMARY_INK))
                                .hover(|button| button.bg(rgb(theme::PRIMARY_HOVER)))
                                .focus(|button| button.border_color(rgb(INK)))
                                .on_click(cx.listener(|inbox, _, window, cx| {
                                    let index = inbox.composer.as_ref().unwrap().last_field;
                                    inbox.compose_inputs[index].read(cx).focus.focus(window);
                                    inbox.save_composer(true, window, cx);
                                })),
                        )
                    })
                    .when(
                        !form.busy && !form.dirty(&self.compose_inputs, cx) && form.draft.is_some(),
                        |row| {
                            row.child(compose_button("new-draft", "New draft").on_click(
                                cx.listener(|inbox, _, window, cx| {
                                    let form = inbox.composer.as_mut().unwrap();
                                    if form.busy || form.dirty(&inbox.compose_inputs, cx) {
                                        return;
                                    }
                                    form.last_field = 0;
                                    form.draft = None;
                                    form.blocked = false;
                                    form.status.clear();
                                    inbox.set_compose_text(Default::default(), cx);
                                    inbox.compose_inputs[0].read(cx).focus.focus(window);
                                    cx.notify();
                                }),
                            ))
                        },
                    )
                    .child(compose_button("close-composer", "Close").on_click(
                        cx.listener(|inbox, _, window, cx| inbox.close_composer(window, cx)),
                    )),
            )
            .child(div().mt_2().child(if composing {
                "Finish typing first".into()
            } else if form.busy {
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
