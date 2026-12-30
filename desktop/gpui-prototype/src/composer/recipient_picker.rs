use std::{ops::Range, time::Duration};

use emc2_gpui_prototype::{compose_text::ComposeText, workspace::RecipientSuggestion};

use super::*;
use crate::compose_input::RECIPIENT_LIMIT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PickerKey {
    account: String,
    field: usize,
    range: Range<usize>,
    query: String,
}

#[derive(Default)]
pub(crate) struct RecipientPicker {
    focused: Option<usize>,
    key: Option<PickerKey>,
    selected: usize,
    results: Vec<RecipientSuggestion>,
    pending: Option<gpui::Task<()>>,
    error: bool,
    suppressed: Option<PickerKey>,
    scroll: gpui::ScrollHandle,
}

impl RecipientPicker {
    fn clear_results(&mut self) {
        self.pending = None;
        self.key = None;
        self.selected = 0;
        self.results.clear();
        self.error = false;
    }

    fn clear_all(&mut self) {
        self.focused = None;
        self.clear_results();
        self.suppressed = None;
    }

    /// Whether an async response still belongs to the focused, unchanged token.
    fn accepts_results(&self, key: &PickerKey, field: usize) -> bool {
        self.focused == Some(field) && self.key.as_ref() == Some(key)
    }
}

/// The comma-delimited recipient token at a collapsed caret, in byte offsets.
pub(crate) fn recipient_token(index: usize, field: &ComposeText) -> Option<(Range<usize>, String)> {
    if !matches!(index, 0 | 3 | 4) || field.is_composing() || !field.selection().is_empty() {
        return None;
    }
    let text = &field.text;
    let caret = field.caret().min(text.len());
    if !text.is_char_boundary(caret) {
        return None;
    }
    let start = text[..caret].rfind(',').map_or(0, |comma| comma + 1);
    let end = text[caret..]
        .find(',')
        .map_or(text.len(), |comma| caret + comma);
    let token = &text[start..end];
    let leading = token.len() - token.trim_start().len();
    let trailing = token.len() - token.trim_end().len();
    let range = start + leading..end - trailing;
    if range.is_empty() || text[range.clone()].encode_utf16().count() > 320 {
        return None;
    }
    Some((range.clone(), text[range].to_owned()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecipientPickerAction {
    Move(isize),
    Insert(usize),
    Hide(usize),
    Dismiss,
    Consume,
}

/// Maps picker-only keystrokes without disturbing ordinary typing or editing keys.
fn picker_key_action_for_platform(
    key: &str,
    modifiers: gpui::Modifiers,
    selected: usize,
    macos: bool,
) -> Option<RecipientPickerAction> {
    let plain = !modifiers.modified();
    if plain && key == "up" {
        Some(RecipientPickerAction::Move(-1))
    } else if plain && key == "down" {
        Some(RecipientPickerAction::Move(1))
    } else if plain && key == "enter" {
        Some(RecipientPickerAction::Insert(selected))
    } else if plain && key == "escape" {
        Some(RecipientPickerAction::Dismiss)
    } else if (key == "delete" || (macos && key == "backspace"))
        && modifiers.shift
        && !modifiers.control
        && !modifiers.platform
        && !modifiers.alt
        && !modifiers.function
    {
        Some(RecipientPickerAction::Hide(selected))
    } else {
        None
    }
}

fn picker_key_action(
    key: &str,
    modifiers: gpui::Modifiers,
    selected: usize,
) -> Option<RecipientPickerAction> {
    picker_key_action_for_platform(key, modifiers, selected, cfg!(target_os = "macos"))
}

/// Decides whether a mapped picker key acts, passes through, or is only consumed.
fn picker_key_dispatch(
    action: RecipientPickerAction,
    held: bool,
    has_results: bool,
    refreshing: bool,
) -> Option<RecipientPickerAction> {
    if held && matches!(action, RecipientPickerAction::Hide(_)) && (has_results || refreshing) {
        return Some(RecipientPickerAction::Consume);
    }
    has_results.then_some(action)
}

/// Whether replacing a token with an address stays inside the recipient field limit.
fn recipient_replacement_fits(text: &str, range: Range<usize>, email: &str) -> bool {
    text[..range.start].encode_utf16().count()
        + email.encode_utf16().count()
        + text[range.end..].encode_utf16().count()
        <= RECIPIENT_LIMIT
}

/// Whether a callback still points at the same row in the active field.
fn current_picker_row(
    results: &[RecipientSuggestion],
    focused: Option<usize>,
    field: usize,
    row: usize,
    id: &str,
) -> bool {
    focused == Some(field) && results.get(row).is_some_and(|item| item.id == id)
}

/// Routes a pointer Hide click to the same non-inserting action as Shift+Delete.
fn pointer_hide_action(
    results: &[RecipientSuggestion],
    focused: Option<usize>,
    field: usize,
    row: usize,
    id: &str,
) -> Option<RecipientPickerAction> {
    current_picker_row(results, focused, field, row, id).then_some(RecipientPickerAction::Hide(row))
}

/// Privacy-safe display text for one recipient suggestion.
fn suggestion_display(privacy: bool, row: usize, suggestion: &RecipientSuggestion) -> String {
    if privacy {
        format!("Suggestion {}", row + 1)
    } else if suggestion.name.trim().is_empty() {
        suggestion.email.clone()
    } else {
        format!("{} <{}>", suggestion.name, suggestion.email)
    }
}

impl Inbox {
    pub(crate) fn recipient_focus_changed(
        &mut self,
        index: usize,
        focused: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.composer.as_mut() {
            if focused && matches!(index, 0 | 3 | 4) {
                form.picker.focused = Some(index);
            } else if focused || form.picker.focused == Some(index) {
                form.picker.focused = None;
                form.picker.clear_results();
            }
        }
        if focused {
            self.refresh_recipient_picker(index, cx);
        } else {
            cx.notify();
        }
    }

    fn recipient_key(&self, index: usize, cx: &App) -> Option<PickerKey> {
        let form = self.composer.as_ref()?;
        let (range, query) = recipient_token(index, &self.compose_inputs[index].read(cx).field)?;
        Some(PickerKey {
            account: form.account.clone(),
            field: index,
            range,
            query,
        })
    }

    /// Refreshes the debounced local suggestions for the focused recipient field.
    pub(crate) fn refresh_recipient_picker(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(form) = self.composer.as_ref() else {
            return;
        };
        if form.picker.focused != Some(index) {
            return;
        }
        let account_connected = self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .accounts
                .iter()
                .any(|account| account.id == form.account)
        });
        let can_query = account_connected
            && self.compose_editable()
            && !form.minimized
            && !form.busy
            && !self.suggestion_change_pending;
        if !can_query {
            if let Some(form) = self.composer.as_mut() {
                form.picker.clear_results();
            }
            return;
        }
        let Some(key) = self.recipient_key(index, cx) else {
            if let Some(form) = self.composer.as_mut() {
                form.picker.suppressed = None;
                form.picker.clear_results();
            }
            return;
        };
        let Some(form) = self.composer.as_mut() else {
            return;
        };
        if form.picker.suppressed.as_ref() != Some(&key) {
            form.picker.suppressed = None;
        }
        if form.picker.suppressed.as_ref() == Some(&key) {
            form.picker.clear_results();
            return;
        }
        if form.picker.key.as_ref() == Some(&key) {
            return;
        }
        form.picker.pending = None;
        form.picker.results.clear();
        form.picker.error = false;
        form.picker.selected = 0;
        form.picker.scroll.scroll_to_item(0);
        form.picker.key = Some(key.clone());
        let api = self.api.clone();
        let executor = cx.background_executor().clone();
        let request_key = key.clone();
        form.picker.pending = Some(cx.spawn(async move |this, cx| {
            executor.timer(Duration::from_millis(150)).await;
            let account = request_key.account.clone();
            let query = request_key.query.clone();
            let result = executor
                .spawn(async move { api.recipient_suggestions(&account, &query) })
                .await;
            this.update(cx, |inbox, cx| {
                let Some(form) = inbox.composer.as_mut() else {
                    return;
                };
                if !form.picker.accepts_results(&request_key, index) {
                    return;
                }
                match result {
                    Ok(results) => {
                        form.picker.selected = 0;
                        form.picker.results = results;
                        form.picker.error = false;
                    }
                    Err(_) => {
                        form.picker.results.clear();
                        form.picker.error = true;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn recipient_picker_active(&self, index: usize) -> bool {
        self.composer.as_ref().is_some_and(|form| {
            form.picker.focused == Some(index) && !form.picker.results.is_empty()
        })
    }

    fn recipient_key_valid(&self, key: &PickerKey, cx: &App) -> bool {
        self.composer.as_ref().is_some_and(|form| {
            form.account == key.account
                && form.picker.focused == Some(key.field)
                && self.compose_editable()
        }) && self
            .recipient_key(key.field, cx)
            .is_some_and(|current| current == *key)
    }

    /// Applies one keyboard or pointer picker action after rechecking its key.
    pub(crate) fn recipient_picker_action(
        &mut self,
        action: RecipientPickerAction,
        cx: &mut Context<Self>,
    ) {
        let Some((key, count)) = self
            .composer
            .as_ref()
            .map(|form| (form.picker.key.clone(), form.picker.results.len()))
        else {
            return;
        };
        let Some(key) = key else {
            return;
        };
        if count == 0 || !self.recipient_key_valid(&key, cx) {
            return;
        }
        match action {
            RecipientPickerAction::Move(direction) => {
                if let Some(form) = self.composer.as_mut() {
                    let count = count as isize;
                    form.picker.selected =
                        (form.picker.selected as isize + direction).rem_euclid(count) as usize;
                    form.picker.scroll.scroll_to_item(form.picker.selected);
                }
                cx.notify();
            }
            RecipientPickerAction::Dismiss => {
                if let Some(form) = self.composer.as_mut() {
                    form.picker.suppressed = Some(key);
                    form.picker.clear_results();
                }
                cx.notify();
            }
            RecipientPickerAction::Insert(row) => {
                let Some(suggestion) = self
                    .composer
                    .as_ref()
                    .and_then(|form| form.picker.results.get(row).cloned())
                else {
                    return;
                };
                let field = key.field;
                let fits = recipient_replacement_fits(
                    &self.compose_inputs[field].read(cx).field.text,
                    key.range.clone(),
                    &suggestion.email,
                );
                if !fits {
                    self.failure_notice(
                        "Recipient not added",
                        "The address would exceed the recipient field limit.".into(),
                        cx,
                    );
                    return;
                }
                if let Some(form) = self.composer.as_mut() {
                    form.picker.suppressed = Some(PickerKey {
                        account: key.account.clone(),
                        field,
                        range: key.range.start..key.range.start + suggestion.email.len(),
                        query: suggestion.email.clone(),
                    });
                    form.picker.clear_results();
                }
                self.compose_inputs[field].update(cx, |input, cx| {
                    input.insert(key.range.clone(), &suggestion.email, cx);
                });
                cx.notify();
            }
            RecipientPickerAction::Hide(row) => {
                if self.suggestion_change_pending {
                    return;
                }
                let Some(suggestion) = self
                    .composer
                    .as_ref()
                    .and_then(|form| form.picker.results.get(row).cloned())
                else {
                    return;
                };
                self.hide_recipient_suggestion(suggestion, cx);
            }
            RecipientPickerAction::Consume => {}
        }
    }

    fn hide_recipient_suggestion(
        &mut self,
        suggestion: RecipientSuggestion,
        cx: &mut Context<Self>,
    ) {
        let Some(csrf) = self.snapshot.as_ref().map(|snapshot| snapshot.csrf.clone()) else {
            return;
        };
        if let Some(form) = self.composer.as_mut() {
            form.picker.clear_results();
        }
        self.suggestion_change_pending = true;
        cx.notify();
        let api = self.api.clone();
        let account = suggestion.account_id.clone();
        let email = suggestion.email.clone();
        let request = cx
            .background_executor()
            .spawn(async move { api.hide_suggestion(&csrf, &account, &email) });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |inbox, cx| {
                inbox.suggestion_change_pending = false;
                if let Some(form) = inbox.composer.as_mut() {
                    form.picker.clear_results();
                }
                match result {
                    Ok(hidden) => {
                        inbox.note_hidden_suggestion(hidden);
                        inbox.status = Some("Suggestion hidden.".into());
                        inbox.load_contacts(cx);
                    }
                    Err(_) => inbox.failure_notice(
                        "Suggestion not hidden",
                        "The suggestion could not be hidden. Try again.".into(),
                        cx,
                    ),
                }
                inbox.refresh_active_recipient_picker(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Handles picker keys before the composer's ordinary Escape shortcut.
    pub(crate) fn recipient_picker_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((field, selected, has_results, refreshing)) =
            self.composer.as_ref().and_then(|form| {
                let field = form.picker.focused?;
                Some((
                    field,
                    form.picker.selected,
                    !form.picker.results.is_empty(),
                    self.suggestion_change_pending || form.picker.key.is_some(),
                ))
            })
        else {
            return false;
        };
        let input = self.compose_inputs[field].read(cx);
        if !input.focus.is_focused(window) || input.field.is_composing() {
            return false;
        }
        let key = &event.keystroke;
        let Some(action) = picker_key_action(&key.key, key.modifiers, selected) else {
            return false;
        };
        let Some(action) = picker_key_dispatch(action, event.is_held, has_results, refreshing)
        else {
            return false;
        };
        if !matches!(action, RecipientPickerAction::Consume) {
            self.recipient_picker_action(action, cx);
        }
        true
    }

    /// Reloads suggestions for whichever recipient field is currently active.
    pub(crate) fn refresh_active_recipient_picker(&mut self, cx: &mut Context<Self>) {
        let focused = self.composer.as_ref().and_then(|form| form.picker.focused);
        if let Some(field) = focused {
            if let Some(form) = self.composer.as_mut() {
                form.picker.clear_results();
            }
            self.refresh_recipient_picker(field, cx);
        }
    }

    /// Drops transient suggestions before the composer leaves.
    pub(crate) fn clear_recipient_picker(&mut self) {
        if let Some(form) = self.composer.as_mut() {
            form.picker.clear_all();
        }
    }

    /// The inline suggestion list under one recipient input.
    pub(crate) fn recipient_picker_view(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let form = self.composer.as_ref()?;
        if form.picker.focused != Some(index) {
            return None;
        }
        let palette = theme::palette();
        if form.picker.results.is_empty() {
            return form.picker.error.then(|| {
                div()
                    .id(gpui::SharedString::from(format!(
                        "recipient-picker-{index}"
                    )))
                    .w_full()
                    .mt_1()
                    .px_2()
                    .py_1()
                    .rounded(px(theme::control_radius()))
                    .bg(rgb(palette.raised))
                    .text_size(px(theme::META_SIZE))
                    .text_color(rgb(palette.muted))
                    .child("Suggestions unavailable.")
                    .into_any_element()
            });
        }
        let privacy = self.settings.privacy;
        let len = form.picker.results.len();
        let selected = form.picker.selected.min(len - 1);
        let rows: Vec<_> = form
            .picker
            .results
            .iter()
            .enumerate()
            .map(|(row, suggestion)| {
                let suggestion = suggestion.clone();
                let display = suggestion_display(privacy, row, &suggestion);
                let account = self.compose_account_label(&suggestion.account_id);
                let insert_row = row;
                let hide_row = row;
                let insert_id = suggestion.id.clone();
                let hide_id = suggestion.id.clone();
                let selected_row = row == selected;
                div()
                    .id(gpui::SharedString::from(format!(
                        "recipient-suggestion-{index}-{row}"
                    )))
                    .w_full()
                    .h(px(46.))
                    .flex_none()
                    .px_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(selected_row, |row| row.bg(rgb(palette.selected)))
                    .child(
                        crate::ui::keep_pointer_focus(div().id(gpui::SharedString::from(format!(
                            "insert-recipient-{index}-{row}"
                        ))))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .cursor_pointer()
                        .child(crate::ui::text_line(
                            display,
                            theme::LABEL_SIZE,
                            palette.ink,
                        ))
                        .child(crate::ui::text_line(
                            account,
                            theme::PREVIEW_SIZE,
                            palette.muted,
                        ))
                        .on_click(cx.listener(
                            move |inbox, _, _, cx| {
                                let current = inbox.composer.as_ref().is_some_and(|form| {
                                    current_picker_row(
                                        &form.picker.results,
                                        form.picker.focused,
                                        index,
                                        insert_row,
                                        &insert_id,
                                    )
                                });
                                if current {
                                    inbox.recipient_picker_action(
                                        RecipientPickerAction::Insert(insert_row),
                                        cx,
                                    );
                                }
                            },
                        )),
                    )
                    .child(
                        crate::ui::keep_pointer_focus(
                            crate::ui::compact_button(
                                gpui::SharedString::from(format!(
                                    "hide-recipient-suggestion-{index}-{row}"
                                )),
                                "Hide suggestion",
                                crate::ui::ActionKind::Ghost,
                                !self.suggestion_change_pending,
                            )
                            .tab_stop(false),
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            let action = inbox.composer.as_ref().and_then(|form| {
                                pointer_hide_action(
                                    &form.picker.results,
                                    form.picker.focused,
                                    index,
                                    hide_row,
                                    &hide_id,
                                )
                            });
                            if let Some(action) = action {
                                inbox.recipient_picker_action(action, cx);
                            }
                        })),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .id(gpui::SharedString::from(format!(
                    "recipient-picker-{index}"
                )))
                .w_full()
                .mt_1()
                .rounded(px(theme::control_radius()))
                .border_1()
                .border_color(rgb(palette.rule))
                .bg(rgb(palette.raised))
                .py_1()
                .child(
                    div()
                        .id("recipient-results")
                        .max_h(px(3. * 46.))
                        .overflow_y_scroll()
                        .track_scroll(&form.picker.scroll)
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .child(
                    div()
                        .px_2()
                        .pt_1()
                        .text_size(px(theme::META_SIZE))
                        .text_color(rgb(palette.muted))
                        .child("Enter inserts · Shift+Delete hides · Esc dismisses"),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(index: usize, text: &str, caret: usize) -> Option<(Range<usize>, String)> {
        let mut field = ComposeText::from(text.to_owned());
        field.place(caret, false);
        recipient_token(index, &field)
    }

    #[test]
    fn recipient_tokens_cover_middle_unicode_and_recipient_fields() {
        for index in [0, 3, 4] {
            let text = "first@example.test, naïve user, next@example.test";
            let caret = text.find("user").unwrap() + 2;
            let (range, query) = token(index, text, caret).unwrap();
            assert_eq!(query, "naïve user");
            assert_eq!(&text[range], "naïve user");
        }
    }

    #[test]
    fn recipient_tokens_reject_other_fields_empty_ime_and_selection() {
        assert_eq!(token(1, "subject", 3), None);
        assert_eq!(token(2, "body", 3), None);
        assert_eq!(token(0, " , ", 1), None);
        let mut field = ComposeText::from("abc".to_owned());
        field.place(2, true);
        assert_eq!(recipient_token(0, &field), None);
        let mut composing = ComposeText::from("abc".to_owned());
        composing.marked = Some(0..1);
        composing.replace(None, "d", usize::MAX, false, Some(Some(0..1)));
        assert!(composing.is_composing());
        assert_eq!(recipient_token(0, &composing), None);
    }

    #[test]
    fn picker_keys_select_insert_hide_or_dismiss_without_capturing_typing() {
        let plain = gpui::Modifiers::default();
        assert_eq!(
            picker_key_action("up", plain, 2),
            Some(RecipientPickerAction::Move(-1))
        );
        assert_eq!(
            picker_key_action("down", plain, 2),
            Some(RecipientPickerAction::Move(1))
        );
        assert_eq!(
            picker_key_action("enter", plain, 2),
            Some(RecipientPickerAction::Insert(2))
        );
        assert_eq!(
            picker_key_action("escape", plain, 2),
            Some(RecipientPickerAction::Dismiss)
        );
        let shift = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            picker_key_action("delete", shift, 2),
            Some(RecipientPickerAction::Hide(2))
        );
        for key in ["delete", "backspace", "tab", "a"] {
            assert_eq!(picker_key_action(key, plain, 2), None);
        }
    }

    #[test]
    fn compact_mac_delete_hides_only_with_shift() {
        let shift = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        let action = |key, modifiers, macos| {
            picker_key_action_for_platform(key, modifiers, 2, macos)
        };
        assert_eq!(
            action("backspace", shift, true),
            Some(RecipientPickerAction::Hide(2))
        );
        assert_eq!(action("backspace", shift, false), None);
        for macos in [true, false] {
            assert_eq!(
                action("delete", shift, macos),
                Some(RecipientPickerAction::Hide(2))
            );
            for key in ["backspace", "delete"] {
                for modifiers in [
                    gpui::Modifiers::default(),
                    gpui::Modifiers {
                        control: true,
                        ..shift
                    },
                    gpui::Modifiers {
                        platform: true,
                        ..shift
                    },
                    gpui::Modifiers {
                        alt: true,
                        ..shift
                    },
                    gpui::Modifiers {
                        function: true,
                        ..shift
                    },
                ] {
                    assert_eq!(action(key, modifiers, macos), None);
                }
            }
        }
    }

    #[test]
    fn held_hide_is_consumed_without_blocking_first_press_or_movement() {
        assert_eq!(
            picker_key_dispatch(RecipientPickerAction::Hide(0), true, true, false),
            Some(RecipientPickerAction::Consume)
        );
        assert_eq!(
            picker_key_dispatch(RecipientPickerAction::Hide(0), true, false, true),
            Some(RecipientPickerAction::Consume)
        );
        assert_eq!(
            picker_key_dispatch(RecipientPickerAction::Hide(0), false, true, false),
            Some(RecipientPickerAction::Hide(0))
        );
        assert_eq!(
            picker_key_dispatch(RecipientPickerAction::Move(1), true, true, false),
            Some(RecipientPickerAction::Move(1))
        );
        assert_eq!(
            picker_key_dispatch(RecipientPickerAction::Hide(0), false, false, false),
            None
        );
    }

    #[test]
    fn recipient_replacement_counts_utf16_units_at_the_exact_limit() {
        for (ascii_len, expected) in [(9987, true), (9988, false)] {
            let prefix = format!("{}\u{1f600},", "a".repeat(ascii_len));
            let text = format!("{prefix}naïve,x");
            let start = prefix.len();
            let end = start + "naïve".len();
            assert_eq!(
                recipient_replacement_fits(&text, start..end, "a@b.test"),
                expected
            );
        }
    }

    #[test]
    fn shift_delete_and_pointer_hide_route_to_the_same_non_inserting_action() {
        let suggestions = vec![RecipientSuggestion {
            id: "opaque".into(),
            account_id: "account".into(),
            email: "person@example.test".into(),
            name: String::new(),
        }];
        let shift = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        let keyboard = picker_key_action("delete", shift, 0);
        let pointer = pointer_hide_action(&suggestions, Some(0), 0, 0, "opaque");
        assert_eq!(keyboard, pointer);
        assert_eq!(pointer, Some(RecipientPickerAction::Hide(0)));
        assert!(!matches!(pointer, Some(RecipientPickerAction::Insert(_))));
        assert_eq!(
            pointer_hide_action(&suggestions, Some(1), 0, 0, "opaque"),
            None
        );
        assert_eq!(
            pointer_hide_action(&suggestions, Some(0), 0, 0, "stale"),
            None
        );
    }

    #[test]
    fn privacy_display_never_uses_names_or_addresses() {
        let suggestion = RecipientSuggestion {
            id: "opaque".into(),
            account_id: "account".into(),
            email: "person@example.test".into(),
            name: "Person Name".into(),
        };
        assert_eq!(suggestion_display(true, 1, &suggestion), "Suggestion 2");
        assert!(!suggestion_display(true, 1, &suggestion).contains("person"));
        assert_eq!(
            suggestion_display(false, 1, &suggestion),
            "Person Name <person@example.test>"
        );
    }

    #[test]
    fn stale_picker_results_are_rejected() {
        let key = PickerKey {
            account: "account".into(),
            field: 0,
            range: 0..4,
            query: "abcd".into(),
        };
        let mut picker = RecipientPicker::default();
        picker.focused = Some(0);
        picker.key = Some(key.clone());
        assert!(picker.accepts_results(&key, 0));
        picker.key = Some(PickerKey {
            query: "abcde".into(),
            range: 0..5,
            ..key.clone()
        });
        assert!(!picker.accepts_results(&key, 0));
        picker.focused = None;
        assert!(!picker.accepts_results(&key, 0));
    }
}
