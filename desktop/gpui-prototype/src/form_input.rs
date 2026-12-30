//! The text field used by Settings, account setup and project forms.
//!
//! Many fields share one real editor: [`Inbox::settings_text_box`] draws every
//! field, and the active one hosts the `ComposeInput::FORM` entity. That gives
//! each field a blinking caret, selection, clipboard, input methods and Tab
//! order, while its value stays in the state it always lived in.

use gpui::{
    App, Context, Div, ElementId, Entity, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    Stateful, Window, div, prelude::*, px, rgb,
};

use crate::{
    Inbox,
    compose_input::{ComposeInput, FormStyle},
    settings::{SettingsField, mask_secret},
    theme,
};

use std::cell::{Cell, RefCell};

/// The shared editor and what it is bound to.
pub(crate) struct FormInput {
    editor: Entity<ComposeInput>,
    focus: FocusHandle,
    /// The field whose text the editor holds.
    bound: Option<SettingsField>,
    /// The bound field's value in the last frame, to tell edits from redraws.
    value: RefCell<String>,
    /// Whether the last frame drew the bound field.
    drawn: Cell<bool>,
    /// Set when a field opens, because a click binds it before it is drawn.
    opened: Cell<bool>,
    /// Tab stops of the fields that are not being edited.
    fields: RefCell<Vec<(SettingsField, FocusHandle)>>,
}

impl FormInput {
    /// Creates the editor and the subscriptions the inbox must keep.
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Inbox>,
    ) -> (Self, [gpui::Subscription; 2]) {
        let focus = cx.focus_handle().tab_stop(true);
        let owner = cx.weak_entity();
        let editor = cx.new(|_| ComposeInput::new(owner, focus.clone(), ComposeInput::FORM));
        let subscriptions = [
            cx.observe(&editor, |inbox, _, cx| inbox.form_text_changed(cx)),
            cx.on_blur(&focus, window, |inbox, window, cx| {
                inbox
                    .form
                    .editor
                    .update(cx, |input, cx| input.blur(window, cx));
                cx.notify();
            }),
        ];
        let form = Self {
            editor,
            focus,
            bound: None,
            value: RefCell::default(),
            drawn: Cell::new(false),
            opened: Cell::new(false),
            fields: RefCell::default(),
        };
        (form, subscriptions)
    }

    /// Whether the user is typing in a form field.
    pub(crate) fn editing(&self, window: &Window) -> bool {
        self.bound.is_some() && self.focus.is_focused(window)
    }

    fn handle(&self, field: &SettingsField, cx: &App) -> FocusHandle {
        let mut fields = self.fields.borrow_mut();
        if let Some((_, handle)) = fields.iter().find(|(known, _)| known == field) {
            return handle.clone();
        }
        let handle = cx.focus_handle().tab_stop(true);
        fields.push((field.clone(), handle.clone()));
        handle
    }
}

/// Whether the shared editor remains bound for this frame.
fn keep_form_editor(focused: bool, drawn: bool, opened: bool) -> bool {
    focused && (drawn || opened)
}

/// Formats the value shown by a field when its editor is not open.
fn resting_field_text(
    value: &str,
    placeholder: &str,
    masked: bool,
    privacy: bool,
) -> String {
    if value.is_empty() {
        placeholder.to_owned()
    } else if masked {
        mask_secret(value)
    } else if privacy {
        "Hidden in privacy mode".to_owned()
    } else {
        value.to_owned()
    }
}

impl Inbox {
    /// Focuses a form field, for example when its form opens.
    pub(crate) fn focus_form_field(&mut self, field: SettingsField, cx: &mut Context<Self>) {
        self.settings_pages.active_field = Some(field);
        cx.notify();
    }

    /// Settles which field is being edited. Call before drawing any field:
    /// focus that landed on a field opens it, and lost focus closes it.
    pub(crate) fn sync_form_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opened = self.form.opened.take();
        let landed = self
            .form
            .fields
            .borrow()
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(field, _)| field.clone());
        if landed.is_some() {
            self.settings_pages.active_field = landed;
        } else if self.form.bound.is_some()
            && self.form.bound == self.settings_pages.active_field
            && !keep_form_editor(
                self.form.focus.is_focused(window),
                self.form.drawn.get(),
                opened,
            )
        {
            self.settings_pages.active_field = None;
        }
        self.form.drawn.set(false);
        let active = self.settings_pages.active_field.clone();
        if active == self.form.bound {
            return;
        }
        self.finish_form_composition(window, cx);
        if active.is_some() {
            self.form.editor.update(cx, |input, _| input.open_form(None));
            self.form.focus.focus(window);
            self.form.opened.set(true);
        } else if self.form.focus.is_focused(window) {
            self.focus.focus(window);
        }
        self.form.bound = active;
    }

    /// Saves text an input method is still composing to the field it was typed
    /// in, before the editor moves to another one.
    fn finish_form_composition(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(field) = self.form.bound.clone() else {
            return;
        };
        let text = self.form.editor.update(cx, |input, cx| {
            input.field.is_composing().then(|| {
                input.blur(window, cx);
                input.field.committed().to_owned()
            })
        });
        if let Some(text) = text {
            self.set_form_value(field, text, cx);
        }
    }

    fn form_text_changed(&mut self, cx: &mut Context<Self>) {
        let editor = self.form.editor.read(cx);
        if editor.field.is_composing() {
            cx.notify();
            return;
        }
        let text = editor.field.committed().to_owned();
        // The blinking caret notifies too; only a real edit is written back.
        if self.form.drawn.get()
            && *self.form.value.borrow() != text
            && let Some(field) = self.form.bound.clone()
        {
            self.form.value.replace(text.clone());
            self.set_form_value(field, text, cx);
        }
        // Also redraws the caret.
        cx.notify();
    }

    /// Keys while a form field is focused. Text reaches the editor through the
    /// platform input handler, so everything else is left alone here and no
    /// single-key shortcut can fire while the user types.
    pub(crate) fn form_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if self.form.editor.read(cx).field.is_composing() {
            return;
        }
        match key.key.as_str() {
            "tab" if !key.modifiers.control && !key.modifiers.alt => {
                if key.modifiers.shift {
                    window.focus_prev();
                } else {
                    window.focus_next();
                }
            }
            "escape" => {
                let field = self.settings_pages.active_field.take();
                self.focus.focus(window);
                match field {
                    Some(SettingsField::Account(_)) => self.close_account_form(window, cx),
                    Some(SettingsField::ProjectName) => self.close_project_form(cx),
                    _ => {}
                }
            }
            "enter" if !key.modifiers.modified() => match self.form.bound {
                Some(SettingsField::PrivacyHiddenInput) => self.submit_privacy_hidden(cx),
                Some(SettingsField::PrivacyVisibleInput) => self.submit_privacy_visible(cx),
                Some(SettingsField::Account(_)) => self.submit_setup(window, cx),
                Some(SettingsField::ProjectName) => self.submit_new_project(cx),
                _ => {
                    self.settings_pages.active_field = None;
                    self.focus.focus(window);
                }
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// One form field. `value` is its current text; the active field shows the
    /// shared editor, and the others are Tab stops that become active on focus.
    pub(crate) fn settings_text_box(
        &self,
        id: impl Into<ElementId>,
        field: SettingsField,
        value: &str,
        placeholder: &'static str,
        masked: bool,
        multiline: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.form.bound.as_ref() == Some(&field) {
            self.form.drawn.set(true);
            self.form.value.replace(value.to_owned());
            let form = FormStyle {
                masked,
                multiline,
                join_lines: field == SettingsField::ProjectName,
                limit: field.max_chars(),
                placeholder,
            };
            let editor = self.form.editor.clone();
            editor.update(cx, |input, _| input.bind_form(value, form));
            return field_frame(id, value, multiline)
                .border_color(rgb(theme::palette().accent))
                .child(editor);
        }
        self.resting_text_box(id, value, placeholder, masked, multiline)
            .track_focus(&self.form.handle(&field, cx))
            .hover(|frame| frame.bg(rgb(theme::hover_fill(theme::field_fill()))))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |inbox, event: &MouseDownEvent, window, cx| {
                    // The editor takes focus instead of this resting field.
                    window.prevent_default();
                    inbox.settings_pages.active_field = Some(field.clone());
                    inbox.sync_form_input(window, cx);
                    let position = event.position;
                    inbox
                        .form
                        .editor
                        .update(cx, |input, _| input.open_form(Some(position)));
                    cx.notify();
                }),
            )
    }

    /// The same field without its editor. Use it directly for a form that is
    /// leaving, where another form may already be using the editor.
    pub(crate) fn resting_text_box(
        &self,
        id: impl Into<ElementId>,
        value: &str,
        placeholder: &'static str,
        masked: bool,
        multiline: bool,
    ) -> Stateful<Div> {
        let shown = resting_field_text(value, placeholder, masked, self.settings.privacy);
        field_frame(id, value, multiline)
            .px_3()
            .when(multiline, |frame| frame.py_2())
            .when(!multiline, |frame| frame.whitespace_nowrap())
            .child(div().w_full().min_w_0().child(shown))
    }
}

/// The box every form field is drawn in.
fn field_frame(id: impl Into<ElementId>, value: &str, multiline: bool) -> Stateful<Div> {
    let palette = theme::palette();
    div()
        .id(id)
        .w_full()
        .when(multiline, |frame| frame.min_h(px(76.)).items_start())
        .when(!multiline, |frame| frame.h(px(theme::FIELD_HEIGHT)).items_center())
        .flex()
        .overflow_hidden()
        .map(theme::field_frame)
        .bg(rgb(theme::field_fill()))
        .text_size(px(theme::LABEL_SIZE))
        .text_color(rgb(if value.is_empty() {
            palette.muted
        } else {
            palette.ink
        }))
        .cursor_text()
}

#[cfg(test)]
mod portable_tests {
    use super::{keep_form_editor, resting_field_text};

    #[test]
    fn form_editor_stays_only_while_focused_and_visible() {
        assert!(keep_form_editor(true, true, false));
        assert!(keep_form_editor(true, false, true));
        assert!(!keep_form_editor(false, true, true));
        assert!(!keep_form_editor(false, false, true));
    }

    #[test]
    fn resting_text_distinguishes_privacy_from_secret_masking() {
        assert_eq!(resting_field_text("", "Placeholder", false, false), "Placeholder");
        assert_eq!(resting_field_text("Receipts", "", false, false), "Receipts");
        assert_eq!(
            resting_field_text("Receipts", "", false, true),
            "Hidden in privacy mode"
        );
        let masked = resting_field_text("secret", "", true, false);
        assert_ne!(masked, "secret");
        assert_eq!(resting_field_text("secret", "", true, true), masked);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::MailApi;

    #[gpui::test]
    fn composed_text_stays_with_the_field_it_was_typed_in(cx: &mut gpui::TestAppContext) {
        // Port 1 refuses connections, so the inbox renders with no mail.
        let api = MailApi::connect(1, "a".repeat(64)).unwrap();
        let (inbox, cx) = cx.add_window_view(|window, cx| Inbox::new(api, None, None, window, cx));
        inbox.update_in(cx, |inbox, window, cx| {
            inbox.focus_form_field(SettingsField::ProjectName, cx);
            inbox.sync_form_input(window, cx);
            inbox.form.editor.update(cx, |input, _| {
                input.field.replace(None, "にほん", 120, false, Some(None));
            });
            inbox.focus_form_field(SettingsField::SectionFilter, cx);
            inbox.sync_form_input(window, cx);
            assert_eq!(inbox.work.project_name, "にほん");
            assert!(inbox.settings_pages.section_filter.is_empty());
        });
    }
}
