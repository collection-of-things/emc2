use super::*;
use crate::motion::{self, Inert, Reveal};
use emc2_gpui_prototype::compose::{
    Attachment, Content, Draft, Outbox, draft_outbox_status,
};
use emc2_gpui_prototype::compose_format::{Format, Styles};

mod recipient_picker;

#[derive(Default)]
pub struct Composer {
    account: String,
    draft: Option<Draft>,
    outbox: Vec<Outbox>,
    busy: bool,
    blocked: bool,
    status: String,
    validation_failed: bool,
    last_field: usize,
    /// The latest read of the Outbox and preferences. A newer read replaces and
    /// cancels it, so an old Outbox never lands after a send. Unlike `busy` it
    /// never locks the fields, so the first characters typed are kept.
    _refresh: Option<gpui::Task<()>>,
    from_open: bool,
    minimized: bool,
    show_cc: bool,
    show_bcc: bool,
    attachments: Vec<Attachment>,
    metadata: Content,
    saved_body: (String, Styles),
    /// The message text this composer opened with, such as a signature. It is
    /// not an edit, so closing it unchanged asks nothing and saves nothing.
    opened_body: (String, Styles),
    template_menu: bool,
    undo_delay: Option<u64>,
    undo_menu: bool,
    about_undo: bool,
    file_limits: bool,
    schedule: bool,
    discard: bool,
    reply_to: Option<(String, String)>,
    expanded: bool,
    pending_send: bool,
    picker: recipient_picker::RecipientPicker,
}

fn body_is(
    body: &emc2_gpui_prototype::compose_text::ComposeText,
    (text, styles): &(String, Styles),
) -> bool {
    text == body.committed() && styles == body.committed_styles()
}

pub(super) fn compose_button(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    compose_button_base(id, label)
        .hover(|button| button.bg(rgb(theme::hover_fill(theme::palette().raised))))
        .active(|button| button.bg(rgb(theme::pressed_fill(theme::palette().raised))))
}

fn compose_button_base(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    crate::ui::keep_pointer_focus(control_base(id, label))
        .text_color(rgb(theme::palette().nav_ink))
        .tab_index(0)
        .border_1()
        .focus(theme::focus_ring)
}

impl Composer {
    /// Stops retrying after an uncertain save or queue outcome and drops active suggestion state.
    fn block_after_failure(&mut self) {
        self.blocked = true;
        self.picker.clear_all();
    }

    fn set_draft(&mut self, draft: Option<Draft>) {
        if self.draft.as_ref().map(|draft| &draft.id) != draft.as_ref().map(|draft| &draft.id) {
            self.discard = false;
        }
        self.draft = draft;
    }

    fn load_extras(&mut self, content: &Content) {
        self.attachments = content.attachments.clone();
        self.saved_body = content
            .html
            .as_ref()
            .and_then(|html| Styles::reopen(html))
            .unwrap_or_else(|| (content.body.clone(), Styles::default()));
        self.opened_body = self.saved_body.clone();
        self.metadata = Content {
            in_reply_to: content.in_reply_to.clone(),
            thread_id: content.thread_id.clone(),
            references: content.references.clone(),
            ..Default::default()
        };
        self.show_cc = !content.cc.is_empty();
        self.show_bcc = !content.bcc.is_empty();
    }

    fn content(
        &self,
        fields: &[gpui::Entity<compose_input::ComposeInput>; 5],
        cx: &App,
    ) -> Content {
        let recipients = |index: usize| {
            fields[index]
                .read(cx)
                .field
                .committed()
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect()
        };
        Content {
            to: recipients(0),
            cc: recipients(3),
            bcc: recipients(4),
            subject: fields[1].read(cx).field.committed().to_owned(),
            attachments: self.attachments.clone(),
            in_reply_to: self.metadata.in_reply_to.clone(),
            thread_id: self.metadata.thread_id.clone(),
            references: self.metadata.references.clone(),
            ..Default::default()
        }
    }

    fn dirty(&self, fields: &[gpui::Entity<compose_input::ComposeInput>; 5], cx: &App) -> bool {
        if !body_is(&fields[2].read(cx).field, &self.opened_body) {
            return true;
        }
        let content = self.content(fields, cx);
        self.draft.as_ref().map_or_else(
            || content != Content::default(),
            |draft| {
                let mut saved = draft.content.clone();
                saved.body.clear();
                saved.html = None;
                saved != content
            },
        )
    }
}

impl Inbox {
    pub(super) fn compose_validation_failed(&self) -> bool {
        self.composer
            .as_ref()
            .is_some_and(|form| form.validation_failed)
    }

    fn format_body(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        if !self.compose_editable() || self.compose_is_composing(window, cx) {
            return;
        }
        let applied = self.compose_inputs[2].update(cx, |input, cx| {
            let selection = input.field.selection();
            let applied = input
                .field
                .styles
                .apply(&input.field.text, selection, format);
            if applied {
                input.focus.focus(window);
                cx.notify();
            }
            applied
        });
        let form = self.composer.as_mut().unwrap();
        form.status = if applied {
            "Formatting applied to the selected text."
        } else if matches!(format, Format::Link) {
            "Select an HTTP, HTTPS or mailto URL in the message."
        } else {
            "Select some message text to format."
        }
        .into();
        cx.notify();
    }

    fn attach_files(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.compose_editable() || self.compose_is_composing(window, cx) {
            return;
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if snapshot.syncing || self.sync_pending {
            self.composer.as_mut().unwrap().status = "Wait for sync before attaching files.".into();
            cx.notify();
            return;
        }
        let csrf = snapshot.csrf.clone();
        let form = self.composer.as_mut().unwrap();
        let account = form.account.clone();
        let count = form.attachments.len();
        let used: u64 = form
            .attachments
            .iter()
            .map(|item| {
                item.size.unwrap_or_else(|| {
                    item.content.as_ref().map_or(0, |content| {
                        (content.len() / 4 * 3
                            - content.bytes().rev().take_while(|&ch| ch == b'=').count())
                            as u64
                    })
                })
            })
            .sum();
        form.busy = true;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        let api = self.api.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) => executor.spawn(async move {
                    if count + paths.len() > 20 { return Err("Choose at most 20 attachments.".to_owned()); }
                    let mut remaining = (25_u64 * 1024 * 1024).saturating_sub(used);
                    let mut uploads = Vec::new();
                    for path in paths {
                        let file = api.upload(&csrf, &account, &path, remaining).map_err(|_| "Attachment upload failed. Check the file and the 25 MiB total limit.".to_owned())?;
                        remaining = remaining.saturating_sub(file.size.ok_or("Attachment size was missing.")?);
                        uploads.push(file);
                    }
                    Ok(uploads)
                }).await,
                Ok(Ok(None)) => Ok(Vec::new()),
                _ => Err("The file picker could not open.".into()),
            };
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                match result {
                    Ok(files) => form.attachments.extend(files),
                    Err(error) => form.status = error,
                }
                inbox.resume_recipient_picker(cx);
                cx.notify();
            }).ok();
        }).detach();
        cx.notify();
    }

    fn change_undo_delay(&mut self, seconds: u64, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        let form = self.composer.as_mut().unwrap();
        if form.busy {
            return;
        }
        let csrf = snapshot.csrf.clone();
        let api = self.api.clone();
        form.undo_menu = false;
        form.busy = true;
        let work = cx.background_executor().spawn(async move {
            let mut preferences = api.preferences()?;
            preferences["undoSendSeconds"] = seconds.into();
            api.write::<serde_json::Value>("PUT", "compose-preferences", &csrf, &preferences)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                if result.is_ok() {
                    form.undo_delay = Some(seconds);
                } else {
                    form.status = "Undo delay could not be saved.".into();
                }
                inbox.resume_recipient_picker(cx);
                // Replaces a read from before the change.
                inbox.refresh_composer(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn discard_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        if form.busy || form.blocked {
            return;
        }
        if !form.discard {
            form.discard = true;
            cx.notify();
            return;
        }
        let Some(draft) = form.draft.clone() else {
            self.dismiss_composer();
            self.focus.focus(window);
            cx.notify();
            return;
        };
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        let handle = window.window_handle();
        let csrf = snapshot.csrf.clone();
        let api = self.api.clone();
        form.busy = true;
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_draft(&csrf, &draft) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                if result.is_ok() {
                    inbox.dismiss_composer();
                    let focus = inbox.focus.clone();
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, _| focus.focus(window));
                    });
                    if inbox.drafts_page {
                        inbox.refresh_drafts_page(cx);
                    }
                    inbox.refresh(cx);
                } else {
                    let form = inbox.composer.as_mut().unwrap();
                    form.busy = false;
                    form.discard = false;
                    form.status =
                        "Draft discard not confirmed. Refresh before trying again.".into();
                    inbox.resume_recipient_picker(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn edit_outbox(&mut self, id: String, review: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let composing = self.compose_is_composing(window, cx);
        let form = self.composer.as_mut().unwrap();
        if form.busy {
            return;
        }
        let Some(entry) = form.outbox.iter().find(|entry| {
            entry.id == id
                && if review {
                    entry.can_edit_or_discard()
                } else {
                    entry.can_undo_send(now_millis())
                }
        }) else {
            return;
        };
        let account_id = entry.account_id.clone();
        let draft_id = entry.source_draft_id.clone();
        let reopen = !composing && !form.dirty(&self.compose_inputs, cx);
        form.busy = true;
        let api = self.api.clone();
        let csrf = snapshot.csrf.clone();
        let window = window.window_handle();
        let work = cx
            .background_executor()
            .spawn(async move { api.edit_outbox(&csrf, &id, &account_id, &draft_id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                match result {
                    Ok(Some(draft)) if reopen && draft.is_supported() => {
                        form.account = draft.account_id.clone();
                        form.blocked = draft.send_unknown;
                        form.status = if form.blocked {
                            "Delivery unknown — draft is read-only. Do not resend."
                        } else if review {
                            "Saved message opened for editing."
                        } else {
                            "Send cancelled before submission."
                        }
                        .into();
                        form.load_extras(&draft.content);
                        let body = form.saved_body.clone();
                        let content = draft.content.clone();
                        form.set_draft(Some(draft));
                        form.reply_to = None;
                        form.schedule = false;
                        inbox.load_compose_text(&content, body, cx);
                        Self::defer_focus_compose_to(window, cx);
                        if inbox.drafts_page {
                            inbox.refresh_drafts_page(cx);
                        }
                    }
                    Ok(Some(draft)) => {
                        form.status = if draft.send_unknown {
                            "Delivery unknown. Review the restored draft in Drafts."
                        } else if review {
                            "The saved message is now in Drafts."
                        } else {
                            "Send cancelled before submission. The draft is in Drafts."
                        }
                        .into();
                        inbox.resume_recipient_picker(cx);
                    }
                    Ok(None) => {
                        form.status =
                            "This draft uses fields unsupported in the preview. It was not changed."
                                .into();
                        inbox.resume_recipient_picker(cx);
                    }
                    Err(_) => {
                        form.status = if review {
                            "Edit not confirmed. Check Outbox and Drafts before trying again."
                        } else {
                            "Undo not confirmed. Check Outbox before trying again."
                        }
                        .into();
                        inbox.resume_recipient_picker(cx);
                    }
                }
                inbox.refresh_composer(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn undo_send_control(
        &self,
        form: &Composer,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if form.busy {
            return None;
        }
        let entry = form
            .outbox
            .iter()
            .rev()
            .find(|entry| entry.can_undo_send(now_millis()))?;
        let id = entry.id.clone();
        Some(
            compose_button("undo-send", "Undo send").on_click(cx.listener(
                move |inbox, _, window, cx| inbox.edit_outbox(id.clone(), false, window, cx),
            )),
        )
    }

    pub fn compose_minimized(&self) -> bool {
        self.composer.as_ref().is_some_and(|form| form.minimized)
    }

    pub fn compose_expanded(&self) -> bool {
        self.composer.as_ref().is_some_and(|form| form.expanded)
    }

    pub fn reply_available(&self, forward: bool) -> bool {
        self.composer.is_none()
            && self.body.is_some()
            && self
                .open
                .and_then(|row| self.snapshot.as_ref()?.messages.get(*self.rows.get(row)?))
                .is_some_and(|mail| {
                    forward
                        || mail
                            .reply_to
                            .as_ref()
                            .or(mail.address.as_ref())
                            .is_some_and(|addr| addr.contains('@'))
                })
    }

    pub fn compose_from_reader(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.compose_from_reader_with_quote(forward, "", true, window, cx);
    }

    /// Opens a forward, or a reply that starts with the text `written` so far.
    fn compose_from_reader_with_quote(
        &mut self,
        forward: bool,
        written: &str,
        include_quote: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.reply_available(forward) {
            return;
        }
        self.cancel_pending_startup();
        let snapshot = self.snapshot.as_ref().unwrap();
        let mail = &snapshot.messages[self.rows[self.open.unwrap()]];
        let account = mail.account_id.clone();
        if forward {
            let id = mail.id.clone();
            let csrf = snapshot.csrf.clone();
            let api = self.api.clone();
            let handle = window.window_handle();
            self.composer = Some(Composer {
                account,
                busy: true,
                ..Default::default()
            });
            self.set_compose_text(Default::default(), cx);
            let work = cx
                .background_executor()
                .spawn(async move { api.forward(&csrf, &id) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                this.update(cx, |inbox, cx| {
                    let form = inbox.composer.as_mut().unwrap();
                    form.busy = false;
                    match result {
                        Ok(draft) if draft.account_id == form.account && draft.is_supported() => {
                            form.load_extras(&draft.content);
                            let body = form.saved_body.clone();
                            let content = draft.content.clone();
                            form.set_draft(Some(draft));
                            inbox.load_compose_text(&content, body, cx);
                            inbox.open_with_closing("", None, cx);
                            Self::defer_focus_compose_to(handle, cx);
                        }
                        _ => {
                            form.status = "Forward could not be prepared. No mail was sent.".into()
                        }
                    }
                    inbox.refresh_composer(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        } else {
            let subject = if mail.subject.to_lowercase().starts_with("re:") {
                mail.subject.clone()
            } else {
                format!("Re: {}", mail.subject)
            };
            let quoted = self.quick_reply_quoted_text().filter(|_| include_quote);
            let mut references = mail.references.clone().unwrap_or_default();
            if let Some(id) = &mail.message_id {
                references.retain(|entry| entry != id);
                references.drain(..references.len().saturating_sub(99));
                references.push(id.clone());
            }
            let address = mail
                .reply_to
                .clone()
                .or_else(|| mail.address.clone())
                .unwrap();
            self.composer = Some(Composer {
                account,
                last_field: 2,
                reply_to: Some((mail.account_id.clone(), mail.id.clone())),
                metadata: Content {
                    in_reply_to: mail.message_id.clone(),
                    thread_id: mail.thread_id.clone(),
                    references: (!references.is_empty()).then_some(references),
                    ..Default::default()
                },
                ..Default::default()
            });
            self.set_compose_text(
                [
                    address,
                    subject,
                    String::new(),
                    String::new(),
                    String::new(),
                ],
                cx,
            );
            self.open_with_closing(written, quoted.as_deref(), cx);
            self.compose_inputs[2].read(cx).focus.focus(window);
            self.refresh_composer(cx);
        }
        cx.notify();
    }

    /// The saved signature of an account as it closes a message, or nothing.
    pub(crate) fn signature_block(&self, account_id: &str) -> String {
        self.snapshot
            .as_ref()
            .and_then(|state| state.compose_preferences.signatures.get(account_id))
            .map(|signature| signature_block(signature))
            .unwrap_or_default()
    }

    /// Whether a reply to the open message is signed.
    pub(crate) fn reply_has_signature(&self) -> bool {
        self.open_message_key()
            .is_some_and(|(account, _)| !self.signature_block(&account).is_empty())
    }

    /// Puts the account's signature and any quoted message under the text
    /// `written` so far, and leaves the caret between them. Forwarded text
    /// already in the message stays below the signature. What would outgrow the
    /// longest message the mail service saves is left out, and the status says so.
    fn open_with_closing(&mut self, written: &str, quoted: Option<&str>, cx: &mut Context<Self>) {
        let Some(account) = self.composer.as_ref().map(|form| form.account.clone()) else {
            return;
        };
        let signature = self.signature_block(&account);
        let text = &self.compose_inputs[2].read(cx).field.text;
        let (closing, left_out) = fitting_closing(&[text, written], &signature, quoted);
        if let (Some(left_out), Some(form)) = (left_out, &mut self.composer) {
            form.status = left_out.into();
        }
        self.compose_inputs[2].update(cx, |input, cx| {
            if input.field.text.is_empty() {
                input.set_text(closing, cx);
            } else {
                input.insert(0..0, &closing, cx);
            }
            input.field.place(0, false);
        });
        let body = &self.compose_inputs[2].read(cx).field;
        if let Some(form) = &mut self.composer {
            form.opened_body = (body.text.clone(), body.styles.clone());
        }
        if !written.is_empty() {
            self.compose_inputs[2].update(cx, |input, cx| input.insert(0..0, written, cx));
        }
    }

    /// Adds a saved template above the signature and any quoted text, and fills
    /// an empty subject.
    fn insert_template(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.compose_editable() || self.compose_is_composing(window, cx) {
            return;
        }
        let Some(template) = self.snapshot.as_ref().and_then(|state| {
            let templates = &state.compose_preferences.templates;
            templates.iter().find(|template| template.id == id).cloned()
        }) else {
            return;
        };
        let signature = self.signature_block(&self.composer.as_ref().unwrap().account);
        let form = self.composer.as_mut().unwrap();
        form.template_menu = false;
        form.status.clear();
        let body = &self.compose_inputs[2].read(cx).field;
        let (range, text) = template_insertion(&body.text, &signature, &template.body);
        if body.text.chars().count() + text.chars().count() > compose_input::BODY_LIMIT {
            form.status = "The message is too long to add this template.".into();
            cx.notify();
            return;
        }
        if self.compose_inputs[1].read(cx).field.text.trim().is_empty() {
            self.compose_inputs[1].update(cx, |input, cx| input.set_text(template.subject, cx));
        }
        self.compose_inputs[2].update(cx, |input, cx| input.insert(range, &text, cx));
        self.compose_inputs[2].read(cx).focus.focus(window);
        cx.notify();
    }

    /// Returns the formatted quoted parent text that will be appended to a reply, if any.
    pub(crate) fn quick_reply_quoted_text(&self) -> Option<String> {
        if self.settings.privacy {
            return None;
        }
        let raw = self.body.as_ref()?.quote_text();
        if raw.trim().is_empty() {
            return None;
        }
        Some(format_quoted_reply(&raw))
    }

    /// Moves any inline quick-reply text into the full floating reply composer.
    pub fn pop_out_quick_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reply_available(false) {
            return;
        }
        // Read live `field.text` so any active IME composition is preserved before clearing.
        let draft_text = self.quick_reply_input.read(cx).field.text.clone();
        let include_quote = self.quick_reply_include_quote;
        self.clear_current_quick_reply_draft();
        self.quick_reply_open = false;
        self.quick_reply_include_quote = true;
        self.quick_reply_quote_preview_open = false;
        self.quick_reply_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.compose_from_reader_with_quote(false, &draft_text, include_quote, window, cx);
    }

    /// Sends the inline quick-reply text through the standard reply composer flow.
    /// When the signature or quote had to be left out, the composer stays open
    /// and says so instead.
    pub fn send_quick_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_reply_input.read(cx).field.is_composing() {
            cx.notify();
            return;
        }
        let draft_text = self
            .quick_reply_input
            .read(cx)
            .field
            .committed()
            .trim()
            .to_owned();
        if draft_text.is_empty() || !self.reply_available(false) {
            return;
        }
        self.pop_out_quick_reply(window, cx);
        if let Some(form) = self.composer.as_mut() {
            if form.busy {
                form.pending_send = true;
                cx.notify();
            } else if form.status.is_empty() {
                self.submit_compose(window, cx);
            }
        }
    }

    /// Discards the current inline quick-reply text and removes any stashed draft for this email.
    pub fn discard_quick_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_current_quick_reply_draft();
        self.quick_reply_open = false;
        self.quick_reply_include_quote = true;
        self.quick_reply_quote_preview_open = false;
        self.quick_reply_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.focus.focus(window);
        cx.notify();
    }

    fn compose_is_composing(&self, window: &Window, cx: &App) -> bool {
        self.compose_inputs
            .iter()
            .chain(
                self.composer
                    .as_ref()
                    .filter(|form| form.schedule)
                    .map(|_| &self.schedule_input),
            )
            .map(|input| input.read(cx))
            .find(|input| input.focus.is_focused(window))
            .is_some_and(|input| input.field.is_composing())
    }

    fn set_compose_text(&self, values: [String; 5], cx: &mut Context<Self>) {
        for (field, value) in self.compose_inputs.iter().zip(values) {
            field.update(cx, |field, cx| field.set_text(value, cx));
        }
    }

    fn load_compose_text(
        &self,
        content: &Content,
        (body, styles): (String, Styles),
        cx: &mut Context<Self>,
    ) {
        self.set_compose_text(
            [
                content.to.join(", "),
                content.subject.clone(),
                body,
                content.cc.join(", "),
                content.bcc.join(", "),
            ],
            cx,
        );
        self.compose_inputs[2].update(cx, |input, cx| {
            input.field.styles = styles;
            cx.notify();
        });
    }

    pub(super) fn compose_editable(&self) -> bool {
        self.composer
            .as_ref()
            .is_some_and(|form| !form.busy && !form.blocked)
    }

    /// A new draft can reuse the focused To field without another GPUI focus event.
    fn focus_compose_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.compose_inputs[0].read(cx).focus.clone();
        if focus.is_focused(window) {
            self.recipient_focus_changed(0, true, cx);
        } else {
            focus.focus(window);
        }
    }

    /// Restored drafts may reuse a To field that already has keyboard focus.
    fn defer_focus_compose_to(window: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = owner.update(cx, |inbox, cx| inbox.focus_compose_to(window, cx));
            });
        });
    }

    pub fn show_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.preview || self.setup.is_some() {
            return;
        }
        if let Some(form) = &mut self.composer {
            form.minimized = false;
            form.reply_to = None;
            self.compose_inputs[form.last_field]
                .read(cx)
                .focus
                .focus(window);
            cx.notify();
            return;
        }
        let Some(account) = self
            .snapshot
            .as_ref()
            .and_then(|state| state.accounts.first())
            .map(|account| account.id.clone())
        else {
            self.status = Some("Connect an account first.".into());
            cx.notify();
            return;
        };
        self.cancel_pending_startup();
        self.composer = Some(Composer {
            account,
            ..Default::default()
        });
        self.set_compose_text(Default::default(), cx);
        self.open_with_closing("", None, cx);
        self.focus_compose_to(window, cx);
        self.refresh_composer(cx);
    }

    pub(crate) fn composer_has_unsaved_or_busy(&self, cx: &App) -> bool {
        self.composer
            .as_ref()
            .is_some_and(|form| form.busy || form.dirty(&self.compose_inputs, cx))
    }

    pub(crate) fn composer_has_unsaved_draft(
        &self,
        account_id: &str,
        draft_id: &str,
        cx: &App,
    ) -> bool {
        self.composer.as_ref().is_some_and(|form| {
            form.draft
                .as_ref()
                .is_some_and(|draft| draft.account_id == account_id && draft.id == draft_id)
                && (form.busy || form.dirty(&self.compose_inputs, cx))
        })
    }

    pub(crate) fn close_composer_if_showing_draft(
        &mut self,
        account_id: &str,
        draft_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.composer.as_mut() else {
            return;
        };
        let matches = form
            .draft
            .as_ref()
            .is_some_and(|draft| draft.account_id == account_id && draft.id == draft_id);
        if !matches {
            return;
        }
        if !form.busy && !form.dirty(&self.compose_inputs, cx) {
            self.dismiss_composer();
        } else {
            // Detach the deleted draft identity so saving creates a new draft instead of failing.
            form.set_draft(None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_loaded_draft_in_composer(
        &mut self,
        account: String,
        draft: Draft,
        outbox: Vec<Outbox>,
        undo_delay: Option<u64>,
        status_override: Option<&'static str>,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let status = status_override.or_else(|| draft_outbox_status(&draft, &outbox));
        let blocked = draft_outbox_status(&draft, &outbox).is_some();
        let mut form = Composer {
            account,
            outbox,
            blocked,
            status: status.unwrap_or("Saved draft opened").into(),
            undo_delay,
            ..Default::default()
        };
        form.load_extras(&draft.content);
        let body = form.saved_body.clone();
        let content = draft.content.clone();
        form.set_draft(Some(draft));
        self.cancel_pending_startup();
        self.composer = Some(form);
        self.load_compose_text(&content, body, cx);
        Self::defer_focus_compose_to(window, cx);
    }

    fn refresh_composer(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.composer else {
            return;
        };
        if form.busy {
            return;
        }
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { (api.outbox(), api.preferences()) });
        form._refresh = Some(cx.spawn(async move |this, cx| {
            let (outbox, preferences) = work.await;
            this.update(cx, |inbox, cx| {
                let Some(form) = inbox.composer.as_mut() else {
                    return;
                };
                form.undo_delay = preferences
                    .ok()
                    .map(|value| value["undoSendSeconds"].as_u64().unwrap_or(10));
                match outbox {
                    Ok(outbox) => form.outbox = outbox,
                    Err(_) if form.blocked => {}
                    Err(error) => form.status = format!("Outbox unavailable: {error}"),
                }
                let should_send = std::mem::take(&mut form.pending_send);
                if should_send {
                    inbox.save_composer_body(true, None, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn save_composer(
        &mut self,
        queue: bool,
        schedule_at: Option<u64>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.compose_is_composing(window, cx) {
            cx.notify();
            return;
        }
        self.save_composer_body(queue, schedule_at, cx);
    }

    fn save_composer_body(
        &mut self,
        queue: bool,
        schedule_at: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let form = self.composer.as_mut().unwrap();
        if form.busy || form.blocked {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let csrf = snapshot.csrf.clone();
        let mut content = form.content(&self.compose_inputs, cx);
        let body = &self.compose_inputs[2].read(cx).field;
        if body_is(body, &form.saved_body)
            && let Some(draft) = &form.draft
        {
            content.body = draft.content.body.clone();
            content.html = draft.content.html.clone();
        } else if let Some((plain, html)) = body.committed_styles().serialize(body.committed()) {
            content.body = plain;
            content.html = Some(html);
        } else {
            content.body = body.committed().to_owned();
        }
        if content
            .html
            .as_ref()
            .is_some_and(|html| html.encode_utf16().count() > 256_000)
        {
            form.status = "Formatted message is too large.".into();
            cx.notify();
            return;
        }
        let saved_body = (body.committed().to_owned(), body.committed_styles().clone());
        let signature = self.signature_block(&self.composer.as_ref().unwrap().account);
        let form = self.composer.as_mut().unwrap();
        if queue && (content.to.is_empty() || unwritten(&content.body, &signature)) {
            form.validation_failed = true;
            form.status = "Add a recipient and message before sending.".into();
            cx.notify();
            return;
        }
        form.validation_failed = false;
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
                || !draft.is_supported()
                || draft.content != content
            {
                return Err(
                    "The saved draft does not match this editor. Review Drafts and Outbox.".into(),
                );
            }
            let delivery = queue.then(|| api.queue_draft(&csrf, &draft, schedule_at));
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((draft, delivery))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                let form = inbox.composer.as_mut().unwrap();
                form.busy = false;
                match result {
                    Ok((draft, delivery)) => {
                        form.opened_body = saved_body.clone();
                        form.saved_body = saved_body;
                        form.set_draft(Some(draft));
                        form.status = match delivery {
                            None => "Draft saved".into(),
                            Some(Ok(entry)) => {
                                let remaining = entry.due_at.saturating_sub(now_millis());
                                if entry.can_undo_send(now_millis()) {
                                    let executor = cx.background_executor().clone();
                                    cx.spawn(async move |this, cx| {
                                        executor.timer(Duration::from_millis(remaining)).await;
                                        this.update(cx, |_, cx| cx.notify()).ok();
                                    }).detach();
                                }
                                form.outbox.retain(|item| item.id != entry.id);
                                form.outbox.push(entry);
                                form.set_draft(None);
                                "Queued. Check Outbox for delivery.".into()
                            }
                            Some(Err(error)) => {
                                form.block_after_failure();
                                format!("Queue not confirmed: {error}. Review Outbox before another send.")
                            }
                        };
                        if form.draft.is_none() {
                            form.schedule = false;
                            form.load_extras(&Content::default());
                            inbox.set_compose_text(Default::default(), cx);
                            inbox.open_with_closing("", None, cx);
                        } else if !queue {
                            inbox.resume_recipient_picker(cx);
                        }
                    }
                    Err(error) => {
                        form.block_after_failure();
                        form.status = format!("Save not confirmed: {error}. Copy your text before closing and review Drafts.");
                    }
                }
                inbox.refresh_composer(cx);
                if inbox.drafts_page {
                    inbox.refresh_drafts_page(cx);
                }
                inbox.refresh(cx);
            }).ok();
        }).detach();
        cx.notify();
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub fn needs_window_close_confirmation(&self, window: &Window, cx: &App) -> bool {
        let quick_reply = self.quick_reply_input.read(cx);
        let has_quick_reply = !quick_reply.field.text.trim().is_empty()
            || quick_reply.field.is_composing()
            || !self.quick_reply_drafts.is_empty();
        has_quick_reply
            || self.composer.as_ref().is_some_and(|form| {
                form.busy
                    || form.blocked
                    || form.dirty(&self.compose_inputs, cx)
                    || self.compose_is_composing(window, cx)
            })
    }

    /// Closes the composer. Its last state is kept only to draw the exit.
    fn dismiss_composer(&mut self) {
        self.clear_recipient_picker();
        self.closing_composer = self.composer.take();
    }

    /// Width of the composer card, `expanded` being 0 to 1.
    pub(crate) fn composer_width(&self, window: &Window, expanded: f32) -> f32 {
        let width = f32::from(window.viewport_size().width)
            - if self.sidebar.open {
                theme::SIDEBAR_WIDTH
            } else {
                0.
            };
        let normal = (width * theme::COMPOSE_WIDTH_FRACTION).min(theme::COMPOSE_WIDTH);
        normal + (width * 0.9 - normal) * expanded
    }

    /// The composer card over the workspace, also while it arrives and leaves.
    /// Expanding and minimizing resize it from its bottom right corner.
    pub(super) fn floating_composer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let open = self.composer.is_some();
        let Some(t) = motion::panel("composer", open) else {
            self.closing_composer = None;
            return None;
        };
        if open {
            self.closing_composer = None;
        } else {
            self.closing_composer.as_ref()?;
            // The pane reads the live composer, so lend it the closed one.
            std::mem::swap(&mut self.composer, &mut self.closing_composer);
        }
        let resize = |key, on| motion::slide(key, f32::from(u8::from(on)), motion::PRESS);
        let expanded = resize("composer-expanded", self.compose_expanded());
        let card_width = self.composer_width(window, expanded);
        let minimized = resize("composer-minimized", self.compose_minimized());
        let height = f32::from(window.viewport_size().height);
        let between = |from: f32, to: f32, t: f32| from + (to - from) * t;
        let card_height = between(
            between(
                (height * theme::COMPOSE_HEIGHT_FRACTION).min(theme::COMPOSE_HEIGHT),
                height * 0.9,
                expanded,
            ),
            theme::COMPOSE_MINIMIZED_HEIGHT,
            minimized,
        );
        let pane = self.compose_pane(window, cx);
        if !open {
            std::mem::swap(&mut self.composer, &mut self.closing_composer);
        }
        Some(
            div()
                .id("floating-composer")
                .occlude()
                .absolute()
                .right(px(theme::COMPOSE_MARGIN))
                .bottom(px(theme::COMPOSE_MARGIN - motion::travel(20., t)))
                .w(px(card_width))
                .h(px(card_height))
                .opacity(t)
                .child(pane)
                .inert(!open),
        )
    }

    fn close_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        if form.busy {
            return;
        }
        if form.dirty(&self.compose_inputs, cx) && !form.blocked {
            form.status = "Save your draft before closing.".into();
        } else {
            self.dismiss_composer();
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
        if self.recipient_picker_key(event, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.compose_inputs[2].read(cx).focus.is_focused(window)
            && event.keystroke.modifiers.secondary()
            && !event.keystroke.modifiers.alt
            && let Some(format) = match event.keystroke.key.as_str() {
                "b" => Some(Format::Bold),
                "i" => Some(Format::Italic),
                "u" => Some(Format::Underline),
                _ => None,
            }
        {
            self.format_body(format, window, cx);
            cx.stop_propagation();
        } else if event.keystroke.key == "escape" {
            let form = self.composer.as_mut().unwrap();
            if form.from_open {
                form.from_open = false;
                self.compose_from_focus.focus(window);
                cx.notify();
            } else if form.template_menu {
                form.template_menu = false;
                self.compose_inputs[2].read(cx).focus.focus(window);
                cx.notify();
            } else {
                self.close_composer(window, cx);
            }
            cx.stop_propagation();
        } else if event.keystroke.modifiers.secondary()
            && event.keystroke.key == "s"
        {
            self.save_composer(false, None, window, cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn compose_field_focused(&mut self, index: usize) {
        if let Some(form) = &mut self.composer {
            form.last_field = index;
        }
    }

    fn compose_tools(&self, form: &Composer, composing: bool, cx: &mut Context<Self>) -> Div {
        let mut formatting = div().flex().items_center().gap_1().flex_wrap();
        for (index, (id, icon, label, format)) in [
            ("format-bold", "bold", "Bold", Format::Bold),
            ("format-italic", "italic", "Italic", Format::Italic),
            (
                "format-underline",
                "underline",
                "Underline",
                Format::Underline,
            ),
            ("format-link", "link", "Link", Format::Link),
            (
                "format-bullets",
                "bullets",
                "Bulleted list",
                Format::Bullets,
            ),
            (
                "format-numbers",
                "numbers",
                "Numbered list",
                Format::Numbers,
            ),
            ("format-quote", "quote", "Quote", Format::Quote),
        ]
        .into_iter()
        .enumerate()
        {
            if index == 3 || index == 4 {
                formatting =
                    formatting.child(div().w(px(1.)).h(px(16.)).bg(rgb(theme::palette().rule)));
            }
            formatting = formatting.child(compose_icon(id, icon, label).on_click(
                cx.listener(move |inbox, _, window, cx| inbox.format_body(format, window, cx)),
            ));
        }
        if !self.compose_inputs[2].read(cx).field.styles.is_empty()
            && !form.busy
            && !form.blocked
            && !composing
        {
            formatting = formatting.child(
                compose_button("clear-compose-format", "Clear formatting").on_click(cx.listener(
                    |inbox, _, _, cx| {
                        inbox.compose_inputs[2].update(cx, |input, cx| {
                            input.field.styles = Styles::default();
                            cx.notify();
                        })
                    },
                )),
            );
        }
        let bytes: u64 = form.attachments.iter().filter_map(|file| file.size).sum();
        let delay = match form.undo_delay.unwrap_or(10) {
            0 => "Off",
            5 => "5 seconds",
            30 => "30 seconds",
            _ => "10 seconds",
        };
        let templates = self
            .snapshot
            .as_ref()
            .map_or(&[][..], |state| &state.compose_preferences.templates);
        let editable = !form.busy && !form.blocked;
        let template_menu = form.template_menu && editable;
        let privacy = self.settings.privacy;
        div().flex().flex_col().gap_2()
            .child(div().flex().flex_wrap().items_center().gap_2()
                .when(!templates.is_empty(), |row| row.child(
                    crate::ui::dropdown_trigger("compose-template", "compose-template-chevron", "Insert template", template_menu, editable)
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            if inbox.compose_editable() {
                                inbox.composer.as_mut().unwrap().template_menu ^= true;
                                cx.notify();
                            }
                        })),
                ))
                .child(compose_button("attach-files", "").gap_2().child(theme::icon("paperclip")).child("Attach files")
                    .on_click(cx.listener(|inbox, _, window, cx| inbox.attach_files(window, cx))))
                .child(compose_button("file-limits", "File limits").on_click(cx.listener(|inbox, _, _, cx| {
                    let form = inbox.composer.as_mut().unwrap();
                    form.file_limits = !form.file_limits;
                    cx.notify();
                })))
                .when(!form.attachments.is_empty(), |row| row.child(format!("{} {} · {bytes} bytes selected", form.attachments.len(), if form.attachments.len() == 1 {"file"} else {"files"}))))
            .reveal("compose-template-menu", template_menu, 8., |column| column.child(
                crate::ui::menu_surface(
                    templates
                        .iter()
                        .enumerate()
                        .map(|(index, template)| {
                            let id = template.id.clone();
                            let (label, subject) = if privacy {
                                (format!("Template {}", index + 1), None)
                            } else {
                                (
                                    template.name.clone(),
                                    (!template.subject.is_empty())
                                        .then(|| template.subject.clone().into()),
                                )
                            };
                            crate::ui::dropdown_item(("compose-template", index), label, subject, false)
                                .on_click(cx.listener(move |inbox, _, window, cx| {
                                    inbox.insert_template(&id, window, cx)
                                }))
                                .into_any_element()
                        })
                        .collect(),
                )
                .id("compose-template-list")
                .max_h(px(220.))
                .overflow_y_scroll(),
            ))
            .reveal("compose-file-limits", form.file_limits, 8., |column| column.child("Up to 20 files · 25 MiB each · 25 MiB total; provider message limits include encoding"))
            .child(formatting)
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child("Undo delay")
                .child(crate::ui::dropdown_trigger("undo-delay", "undo-delay-chevron", delay, form.undo_menu, !form.busy).on_click(cx.listener(|inbox, _, _, cx| {
                    let form = inbox.composer.as_mut().unwrap();
                    if !form.busy {
                        form.undo_menu = !form.undo_menu;
                        cx.notify();
                    }
                })))
                .child(compose_button("about-undo", "About undo").on_click(cx.listener(|inbox, _, _, cx| {
                    let form = inbox.composer.as_mut().unwrap();
                    form.about_undo = !form.about_undo;
                    cx.notify();
                }))))
            .reveal("undo-delay-menu", form.undo_menu && !form.busy, 8., |column| column.child(
                crate::ui::menu_surface(
                    [
                        ("undo-off", "Off", 0u64),
                        ("undo-five", "5 seconds", 5),
                        ("undo-ten", "10 seconds", 10),
                        ("undo-thirty", "30 seconds", 30),
                    ]
                    .into_iter()
                    .map(|(id, label, seconds)| {
                        crate::ui::dropdown_item(id, label, None, form.undo_delay.unwrap_or(10) == seconds)
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                inbox.change_undo_delay(seconds, cx)
                            }))
                            .into_any_element()
                    })
                    .collect(),
                ),
            ))
            .reveal("compose-about-undo", form.about_undo, 8., |column| column.child("Cancel before submission. No recall after acceptance."))
    }

    fn schedule_controls(&self, cx: &mut Context<Self>) -> Div {
        div().flex().flex_col().gap_2()
            .child("Emc² must be running and online to send. Review a missed schedule. There is no recall after acceptance.")
            .child(div().flex().flex_wrap().gap_1().children([
                ("schedule-tomorrow", "Tomorrow morning", false),
                ("schedule-monday", "Monday morning", true),
            ].map(|(id, label, monday)| compose_button(id, label).on_click(cx.listener(
                move |inbox, _, _, cx| inbox.schedule_input.update(cx, |input, cx| {
                    input.set_text(mail_date::schedule_preset(now_millis(), monday), cx);
                }),
            )))))
            .child("Local date and time (YYYY-MM-DDTHH:MM)")
            .child(self.schedule_input.clone())
    }

    fn submit_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.composer.as_mut().unwrap();
        let scheduled = if form.schedule {
            let input = self.schedule_input.read(cx);
            let Some(at) = mail_date::schedule_timestamp(input.field.committed(), now_millis())
            else {
                form.status =
                    "Choose a valid local date and time between one minute and 366 days from now."
                        .into();
                input.focus.focus(window);
                cx.notify();
                return;
            };
            Some(at)
        } else {
            None
        };
        self.compose_inputs[form.last_field]
            .read(cx)
            .focus
            .focus(window);
        self.save_composer(true, scheduled, window, cx);
    }

    pub fn compose_pane(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let form = self.composer.as_ref().unwrap();
        let privacy = self.settings.privacy;
        let composing = self.compose_is_composing(window, cx);
        let sender = self
            .snapshot
            .iter()
            .flat_map(|state| &state.accounts)
            .find(|account| account.id == form.account)
            .map(|account| {
                if privacy {
                    "••••••••"
                } else {
                    &account.email
                }
            })
            .unwrap_or("No sender");
        let panel = div()
            .id("compose-pane")
            .w_full()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .map(theme::floating_surface)
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_weight(FontWeight::SEMIBOLD)
                    .pb_2()
                    .mb_2()
                    .border_b_1()
                    .border_color(rgb(theme::palette().rule))
                    .child(if form.reply_to.is_some() {
                        "Reply"
                    } else {
                        "New message"
                    })
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                compose_icon(
                                    "minimize-composer",
                                    if form.minimized { "expand" } else { "minimize" },
                                    if form.minimized { "Expand" } else { "Minimize" },
                                )
                                .on_click(cx.listener(
                                    |inbox, _, window, cx| {
                                        let form = inbox.composer.as_mut().unwrap();
                                        form.minimized = !form.minimized;
                                        if form.minimized {
                                            inbox.compose_close_focus.focus(window);
                                        } else {
                                            inbox.compose_inputs[form.last_field]
                                                .read(cx)
                                                .focus
                                                .focus(window);
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                compose_icon("expand-composer", "expand", "Expand to window")
                                    .on_click(cx.listener(|inbox, _, window, cx| {
                                        let form = inbox.composer.as_mut().unwrap();
                                        form.expanded = !form.expanded;
                                        form.minimized = false;
                                        inbox.compose_inputs[form.last_field]
                                            .read(cx)
                                            .focus
                                            .focus(window);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                icon_control(
                                    "close-composer",
                                    "close",
                                    "Close",
                                    &self.compose_close_focus,
                                )
                                .on_click(cx.listener(
                                    |inbox, _, window, cx| inbox.close_composer(window, cx),
                                )),
                            ),
                    ),
            )
            .when(!form.minimized, |panel| {
                panel
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(theme::COMPOSE_FIELD_GAP))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(theme::COMPOSE_FIELD_GAP))
                                    .child(compose_label("From"))
                                    .child(
                                        focused_control(
                                            "compose-from",
                                            "",
                                            &self.compose_from_focus,
                                        )
                                        .flex_1()
                                        .min_w_0()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_align(gpui::TextAlign::Left)
                                                .text_ellipsis()
                                                .child(sender.to_owned()),
                                        )
                                        .child(crate::ui::dropdown_chevron(
                                            "compose-from",
                                            form.from_open,
                                            theme::palette().muted,
                                        ))
                                        .on_click(
                                            cx.listener(|inbox, _, window, cx| {
                                                inbox.compose_from_focus.focus(window);
                                                let form = inbox.composer.as_mut().unwrap();
                                                form.from_open = !form.from_open;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .reveal("compose-from", form.from_open, theme::COMPOSE_FIELD_GAP, |selector| {
                                selector.child(crate::ui::menu_surface(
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
                                            crate::ui::dropdown_item(
                                                gpui::SharedString::from(format!(
                                                    "sender-account-{id}"
                                                )),
                                                label,
                                                None,
                                                id == form.account,
                                            )
                                                .on_click(cx.listener(
                                                    move |inbox, _, window, cx| {
                                                        inbox.compose_from_focus.focus(window);
                                                        let form = inbox.composer.as_mut().unwrap();
                                                        form.from_open = false;
                                                        if !form.busy
                                                            && !form
                                                                .dirty(&inbox.compose_inputs, cx)
                                                            && form.account != id
                                                        {
                                                            *form = Composer {
                                                                account: id.clone(),
                                                                ..Default::default()
                                                            };
                                                            inbox.set_compose_text(
                                                                Default::default(),
                                                                cx,
                                                            );
                                                            inbox.open_with_closing("", None, cx);
                                                            inbox.refresh_composer(cx);
                                                        }
                                                        cx.notify();
                                                    },
                                                ))
                                                .into_any_element()
                                        })
                                        .collect(),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(compose_button("show-cc", "Cc").on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    inbox.composer.as_mut().unwrap().show_cc = true;
                                    inbox.compose_inputs[3].read(cx).focus.focus(window);
                                    cx.notify();
                                },
                            )))
                            .child(compose_button("show-bcc", "Bcc").on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    inbox.composer.as_mut().unwrap().show_bcc = true;
                                    inbox.compose_inputs[4].read(cx).focus.focus(window);
                                    cx.notify();
                                },
                            ))),
                    )
                    .children(
                        [
                            (0, "To"),
                            (3, "Cc"),
                            (4, "Bcc"),
                            (1, "Subject"),
                            (2, "Message"),
                        ]
                        .into_iter()
                        .filter(|(index, _)| {
                            (*index != 3 || form.show_cc) && (*index != 4 || form.show_bcc)
                        })
                        .map(|(index, label)| {
                            let mut field = div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(self.compose_inputs[index].clone());
                            if let Some(picker) = self.recipient_picker_view(index, cx) {
                                field = field.child(picker);
                            }
                            div()
                                .mt_2()
                                .flex()
                                .gap(px(theme::COMPOSE_FIELD_GAP))
                                .items_start()
                                .child(compose_label(label).pt_2())
                                .child(field)
                        }),
                    )
                    .child(self.compose_tools(form, composing, cx).mt_2())
                    .reveal("compose-schedule", form.schedule, 0., |panel| {
                        panel.child(self.schedule_controls(cx))
                    })
                    .reveal("compose-discard", form.discard, 0., |panel| {
                        panel.child(
                            div()
                                .flex()
                                .gap_2()
                                .child("Discard this draft?")
                                .child(compose_button("cancel-discard-draft", "Cancel").on_click(
                                    cx.listener(|inbox, _, _, cx| {
                                        inbox.composer.as_mut().unwrap().discard = false;
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    compose_button("confirm-discard-draft", "Discard draft")
                                        .on_click(cx.listener(
                                            |inbox, event: &ClickEvent, window, cx| {
                                                if event.click_count() == 1 {
                                                    inbox.discard_compose(window, cx);
                                                }
                                            },
                                        )),
                                ),
                        )
                    })
                    .children(
                        form.attachments
                            .iter()
                            .enumerate()
                            .map(|(index, attachment)| {
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .child(if privacy {
                                        "Attachment".into()
                                    } else {
                                        attachment.filename.clone()
                                    })
                                    .child(
                                        crate::ui::keep_pointer_focus(
                                            div().id(("remove-compose-attachment", index)),
                                        )
                                            .tab_index(0)
                                            .border_1()
                                            .focus(theme::focus_ring)
                                            .child("Remove")
                                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                                if inbox.compose_editable()
                                                    && let Some(form) = inbox.composer.as_mut()
                                                    && index < form.attachments.len()
                                                {
                                                    form.attachments.remove(index);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                            }),
                    )
                    .child(
                        div()
                            .mt_3()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .when(composing, |row| {
                                row.children(["Save draft", "Send"].map(|label| {
                                    div()
                                        .px_3()
                                        .h(px(theme::CONTROL_HEIGHT))
                                        .flex()
                                        .items_center()
                                        .rounded(px(theme::control_radius()))
                                        .bg(rgb(theme::palette().soft))
                                        .text_size(px(theme::LABEL_SIZE))
                                        .text_color(rgb(theme::palette().control_disabled))
                                        .child(label)
                                }))
                            })
                            .when(!composing && !form.busy && !form.blocked, |row| {
                                row.child(compose_button("save-draft", "Save draft").on_click(
                                    cx.listener(|inbox, _, window, cx| {
                                        let index = inbox.composer.as_ref().unwrap().last_field;
                                        inbox.compose_inputs[index].read(cx).focus.focus(window);
                                        inbox.save_composer(false, None, window, cx);
                                    }),
                                ))
                                .child(
                                    theme::mark(compose_button_base(
                                        "queue-draft",
                                        if form.schedule {
                                            "Schedule send"
                                        } else {
                                            "Send"
                                        },
                                    ))
                                    .h(px(theme::FIELD_HEIGHT))
                                    .px_4()
                                    .font_weight(FontWeight::MEDIUM)
                                    .bg(rgb(theme::palette().primary))
                                    .text_color(rgb(theme::palette().primary_ink))
                                    .hover(|button| button.bg(rgb(theme::palette().primary_hover)))
                                    .map(theme::button_frame)
                                    .focus(theme::focus_ring)
                                    .on_click(cx.listener(
                                        |inbox, _, window, cx| {
                                            inbox.submit_compose(window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    compose_button(
                                        "send-later",
                                        if form.schedule {
                                            "Cancel scheduling"
                                        } else {
                                            "Send later"
                                        },
                                    )
                                    .on_click(cx.listener(
                                        |inbox, _, _, cx| {
                                            let form = inbox.composer.as_mut().unwrap();
                                            form.schedule = !form.schedule;
                                            if form.schedule {
                                                inbox.schedule_input.update(cx, |input, cx| {
                                                    input.set_text(
                                                        mail_date::schedule_preset(
                                                            now_millis(),
                                                            false,
                                                        ),
                                                        cx,
                                                    )
                                                });
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(div().flex_1())
                                .child(
                                    compose_icon("discard-message", "trash", "Discard draft")
                                        .on_click(cx.listener(|inbox, _, window, cx| {
                                            inbox.composer.as_mut().unwrap().discard = false;
                                            inbox.discard_compose(window, cx);
                                        })),
                                )
                            })
                            .when(
                                !composing
                                    && !form.busy
                                    && !form.dirty(&self.compose_inputs, cx)
                                    && form.draft.is_some(),
                                |row| {
                                    row.child(compose_button("new-draft", "New draft").on_click(
                                        cx.listener(|inbox, _, window, cx| {
                                            if inbox.compose_is_composing(window, cx) {
                                                return;
                                            }
                                            let form = inbox.composer.as_mut().unwrap();
                                            if form.busy || form.dirty(&inbox.compose_inputs, cx) {
                                                return;
                                            }
                                            form.last_field = 0;
                                            form.set_draft(None);
                                            form.reply_to = None;
                                            form.schedule = false;
                                            form.load_extras(&Content::default());
                                            form.blocked = false;
                                            form.status.clear();
                                            inbox.set_compose_text(Default::default(), cx);
                                            inbox.open_with_closing("", None, cx);
                                            inbox.focus_compose_to(window, cx);
                                            cx.notify();
                                        }),
                                    ))
                                },
                            ),
                    )
                    .child(div().mt_2().child(if composing {
                        "Finish typing first".into()
                    } else if form.busy {
                        "Working…".into()
                    } else {
                        form.status.clone()
                    }))
                    .children(self.undo_send_control(form, cx))
            });
        panel
    }

    pub(crate) fn compose_account_label(&self, account_id: &str) -> String {
        self.snapshot
            .iter()
            .flat_map(|state| &state.accounts)
            .enumerate()
            .find(|(_, account)| account.id == account_id)
            .map_or_else(
                || "Unknown account".into(),
                |(index, account)| {
                    if self.settings.privacy {
                        format!("Account {}", index + 1)
                    } else {
                        account.email.clone()
                    }
                },
            )
    }
}

fn compose_icon(id: &'static str, icon: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    compose_button(id, "")
        .p_0()
        .size(px(theme::ICON_CELL))
        .justify_center()
        .child(theme::icon(icon))
        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
}

fn compose_label(label: &'static str) -> Div {
    div()
        .w(px(theme::COMPOSE_LABEL_WIDTH))
        .flex_none()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(rgb(theme::palette().muted))
        .child(label)
}

fn format_quoted_reply(raw: &str) -> String {
    raw.lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A signature as it closes a message, below the standard `-- ` delimiter.
fn signature_block(signature: &str) -> String {
    let signature = signature.trim_end();
    if signature.trim().is_empty() {
        String::new()
    } else {
        format!("\n\n-- \n{signature}")
    }
}

/// Everything below the text the user writes: the signature, then the quote.
fn message_closing(signature: &str, quoted: Option<&str>) -> String {
    match quoted.filter(|quoted| !quoted.is_empty()) {
        Some(quoted) => format!("{signature}\n\n{quoted}"),
        None => signature.to_owned(),
    }
}

/// The longest message the mail service saves, in UTF-16 units.
const MESSAGE_LIMIT: usize = 1_000_000;

/// The most of the closing that fits below `texts`, and what to tell the user
/// about the rest. The quote matters more than the signature.
fn fitting_closing(
    texts: &[&str],
    signature: &str,
    quoted: Option<&str>,
) -> (String, Option<&'static str>) {
    let units = |text: &str| text.encode_utf16().count();
    let used: usize = texts.iter().map(|text| units(text)).sum();
    let unsigned = "The message is too long to add your signature.";
    let unquoted = "The message is too long to include the original.";
    [
        (signature, quoted, None),
        ("", quoted, Some(unsigned)),
        (signature, None, Some(unquoted)),
    ]
    .into_iter()
    .map(|(signature, quoted, left_out)| (message_closing(signature, quoted), left_out))
    .find(|(closing, _)| used + units(closing) <= MESSAGE_LIMIT)
    .unwrap_or((String::new(), Some(quoted.map_or(unsigned, |_| unquoted))))
}

/// A message without any text of its own, only the signature it opened with.
fn unwritten(body: &str, signature: &str) -> bool {
    body.is_empty() || !signature.is_empty() && body.trim() == signature.trim()
}

/// Where the written text ends and its signature, forwarded message or trailing
/// quote begins.
fn written_end(text: &str, signature: &str) -> usize {
    let quote = {
        let mut start = text.len();
        for line in text.split_inclusive('\n').rev() {
            if !line.starts_with('>') {
                break;
            }
            start -= line.len();
        }
        (start < text.len()).then_some(start)
    };
    [
        (!signature.is_empty())
            .then(|| text.find(signature))
            .flatten(),
        text.find("\n\n---------- Forwarded message ----------"),
        quote,
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(text.len())
}

/// The bytes a template replaces and the text that goes there. Written text
/// stays, separated from the template by one blank line.
fn template_insertion(
    text: &str,
    signature: &str,
    template: &str,
) -> (std::ops::Range<usize>, String) {
    let end = written_end(text, signature);
    let written = text[..end].trim_end();
    let before = if written.is_empty() { "" } else { "\n\n" };
    // The closing brings its own blank line, except a quote found on its own.
    let after = if text[end..].starts_with('>') { "\n\n" } else { "" };
    (
        written.len()..end,
        format!("{before}{}{after}", template.trim_end()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_buttons_register_hover_once() {
        let _ = compose_button("save-draft", "Save draft");
        let _ = compose_button_base("queue-draft", "Send")
            .hover(|button| button.bg(rgb(theme::palette().primary_hover)));
    }

    #[test]
    fn a_reply_closes_with_its_signature_and_then_the_quote() {
        let quoted = format_quoted_reply("Line one\nLine two");
        assert_eq!(quoted, "> Line one\n> Line two");
        let signature = signature_block("Best,\nAda\n");
        assert_eq!(signature, "\n\n-- \nBest,\nAda");
        assert_eq!(
            message_closing(&signature, Some(&quoted)),
            "\n\n-- \nBest,\nAda\n\n> Line one\n> Line two"
        );
        assert_eq!(message_closing(&signature, None), signature);
        assert_eq!(message_closing("", Some(&quoted)), format!("\n\n{quoted}"));
        assert_eq!(message_closing("", None), "");
        assert_eq!(signature_block(" \n "), "");
    }

    #[test]
    fn a_signature_alone_is_not_a_message() {
        let signature = signature_block("Best,\nAda");
        assert!(unwritten("", "") && unwritten("", &signature));
        assert!(unwritten(&signature, &signature));
        assert!(unwritten(signature.trim_start(), &signature));
        assert!(!unwritten(&format!("Hi{signature}"), &signature));
        assert!(!unwritten(&format!("{signature}\n\n> Old"), &signature));
        assert!(!unwritten("Hi", ""));
    }

    #[test]
    fn only_the_part_of_the_closing_that_fits_is_added() {
        let room = |units: usize| "é".repeat(MESSAGE_LIMIT - units);
        let forward = |units, signature| fitting_closing(&[&room(units)], signature, None);
        assert_eq!(forward(4, "Best"), ("Best".into(), None));
        let (closing, left_out) = forward(4, "Best,");
        assert!(closing.is_empty() && left_out.unwrap().contains("signature"));
        // An emoji takes two of the units the mail service counts.
        assert!(forward(4, "👋👋").1.is_none() && forward(4, "👋👋👋").1.is_some());

        // The quote stays when only the signature is too much, and the text
        // written so far counts too.
        let quote = format!("> {}", room(20));
        let reply = |written| fitting_closing(&["", written], "\n\n-- \nAda", Some(&quote));
        assert_eq!(reply("Yes"), (format!("\n\n-- \nAda\n\n{quote}"), None));
        let (closing, left_out) = reply("Yes, please.");
        assert_eq!(closing, format!("\n\n{quote}"));
        assert!(left_out.unwrap().contains("signature"));
        let (closing, left_out) = reply("Yes, please do that.");
        assert_eq!(closing, "\n\n-- \nAda");
        assert!(left_out.unwrap().contains("original"));
    }

    #[test]
    fn templates_go_above_the_signature_forward_and_quote() {
        let insert = |text: &str, signature: &str| {
            let (range, added) = template_insertion(text, signature, "Thanks for writing.\n");
            let mut text = text.to_owned();
            text.replace_range(range, &added);
            text
        };
        let signature = signature_block("Ada");
        assert_eq!(insert("", ""), "Thanks for writing.");
        assert_eq!(insert("Hello", ""), "Hello\n\nThanks for writing.");
        assert_eq!(
            insert(&signature, &signature),
            "Thanks for writing.\n\n-- \nAda"
        );
        assert_eq!(
            insert(&format!("Hello{signature}\n\n> Old"), &signature),
            "Hello\n\nThanks for writing.\n\n-- \nAda\n\n> Old"
        );
        assert_eq!(
            insert("\n\n> Old\n> mail", ""),
            "Thanks for writing.\n\n> Old\n> mail"
        );
        let forward = "\n\n---------- Forwarded message ----------\nFrom: x";
        assert_eq!(insert(forward, ""), format!("Thanks for writing.{forward}"));
        assert_eq!(
            insert(&format!("{signature}{forward}"), &signature),
            format!("Thanks for writing.{signature}{forward}")
        );
    }
}
