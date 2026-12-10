//! Shared GPUI interface primitives backed by `theme` tokens.
//!
//! Every view (inbox, reader, composer, Settings, work pages) should compose
//! buttons, icon controls, segmented tabs, switches, cards and text rows from
//! this module so spacing, radii and focus behavior stay uniform.

use gpui::{
    AnyElement, Context, Div, FocusHandle, FontWeight, IntoElement, MouseButton, SharedString,
    Stateful, Window, div, prelude::*, px, rgb,
};

use crate::theme;

/// Keeps keyboard focus where it was when a pointer presses a control, so a
/// mouse click never leaves a keyboard focus outline behind.
pub(crate) fn keep_pointer_focus<T: InteractiveElement>(element: T) -> T {
    element.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// Floating tooltip bubble inset below the pointer so it clears neighboring controls.
pub(crate) struct ControlTooltip(pub(crate) &'static str);

impl Render for ControlTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pt(px(theme::TOOLTIP_OFFSET)).child(
            theme::menu_shadow(div())
                .px_2()
                .py_1()
                .rounded(px(theme::TOOLTIP_RADIUS))
                .bg(rgb(theme::palette().raised))
                .text_color(rgb(theme::palette().ink))
                .text_size(px(theme::PREVIEW_SIZE))
                .whitespace_nowrap()
                .border_1()
                .border_color(rgb(theme::palette().quiet_border))
                .child(self.0),
        )
    }
}

/// Base geometry for quiet inline controls; reserves a transparent 1px border
/// so keyboard focus swaps color without shifting layout.
pub(crate) fn control_base(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .h(px(theme::CONTROL_HEIGHT))
        .flex()
        .items_center()
        .text_size(px(theme::LABEL_SIZE))
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .child(label)
}

/// Quiet inline button with a soft hover fill.
pub(crate) fn control(id: &'static str, label: &'static str) -> Stateful<Div> {
    control_base(id, label).hover(|button| {
        button
            .bg(rgb(theme::palette().selected))
            .text_color(rgb(theme::palette().ink))
    })
}

/// Keyboard-focusable variant of `control`.
pub(crate) fn focused_control(
    id: &'static str,
    label: &'static str,
    focus: &FocusHandle,
) -> Stateful<Div> {
    control(id, label)
        .track_focus(focus)
        .focus(theme::focus_ring)
}

/// Quiet icon-only button without a resting border, with hover wash and tooltip.
pub(crate) fn icon_button(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
) -> Stateful<Div> {
    keep_pointer_focus(control_base(id, ""))
        .p_0()
        .size(px(theme::CONTROL_HEIGHT))
        .flex_none()
        .justify_center()
        .text_color(rgb(theme::palette().muted))
        .hover(|button| {
            button
                .bg(rgb(theme::palette().control_hover))
                .text_color(rgb(theme::palette().ink))
        })
        .tab_index(0)
        .focus(theme::focus_ring)
        .child(theme::icon(icon))
        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
}

/// Quiet secondary text action button (subtle fill on hover, no harsh resting outline).
pub(crate) fn text_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(control_base(id, label))
        .px_3()
        .bg(rgb(palette.soft))
        .text_color(rgb(palette.ink))
        .hover(|button| button.bg(rgb(palette.control_hover)))
        .tab_index(0)
        .focus(theme::focus_ring)
}

#[derive(Clone, Copy)]
pub(crate) enum ActionKind {
    Primary,
    Secondary,
    Ghost,
}

/// Labelled form action button: filled primary, quiet tonal secondary, or borderless ghost.
pub(crate) fn action_button(
    id: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    kind: ActionKind,
    enabled: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    let (bg, ink, hover, radius) = match kind {
        ActionKind::Primary => (
            Some(palette.primary),
            palette.primary_ink,
            palette.primary_hover,
            theme::PRIMARY_RADIUS,
        ),
        ActionKind::Secondary => (
            Some(palette.soft),
            palette.ink,
            palette.control_hover,
            theme::CONTROL_RADIUS,
        ),
        ActionKind::Ghost => (None, palette.nav_ink, palette.selected, theme::CONTROL_RADIUS),
    };
    div()
        .id(id)
        .h(px(theme::FIELD_HEIGHT))
        .px_4()
        .flex()
        .items_center()
        .rounded(px(radius))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(theme::LABEL_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ink))
        .when_some(bg, |button, bg| button.bg(rgb(bg)))
        .track_focus(focus)
        .focus(theme::focus_ring)
        .child(label)
        .map(|button| {
            if enabled {
                keep_pointer_focus(button)
                    .cursor_pointer()
                    .hover(move |button| button.bg(rgb(hover)))
            } else {
                button.opacity(0.55).cursor_default()
            }
        })
}

/// Compact mono count label for sidebar rows, tabs and section headings.
pub(crate) fn count_badge(count: usize) -> Div {
    div()
        .flex_none()
        .font_family(theme::META_FONT)
        .text_size(px(theme::META_SIZE))
        .text_color(rgb(theme::palette().muted))
        .child(count.to_string())
}

/// Plain muted shortcut hint without a keycap border or background.
pub(crate) fn shortcut_hint(key: SharedString) -> Div {
    div()
        .flex_none()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::META_FONT)
        .text_size(px(theme::META_SIZE))
        .text_color(rgb(theme::palette().muted))
        .child(key)
}

/// On/off toggle switch; knob sits right and track fills with accent when on.
pub(crate) fn switch(id: &'static str, on: bool) -> Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id))
        .flex_none()
        .w(px(theme::SWITCH_WIDTH))
        .h(px(theme::SWITCH_HEIGHT))
        .p(px(2.))
        .flex()
        .items_center()
        .when(on, |track| track.justify_end())
        .rounded_full()
        .bg(rgb(if on {
            palette.accent
        } else {
            palette.control_border
        }))
        .cursor_pointer()
        .tab_index(0)
        .border_1()
        .border_color(gpui::transparent_black())
        .focus(theme::focus_ring)
        .child(div().size(px(14.)).rounded_full().bg(rgb(0xffffff)))
}

/// Container for mutually exclusive segmented options (Settings and work pages).
pub(crate) fn segmented_group(children: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .flex()
        .flex_none()
        .p(px(2.))
        .gap_0p5()
        .rounded(px(theme::CONTROL_RADIUS))
        .bg(rgb(theme::palette().soft))
        .children(children)
}

/// One option inside `segmented_group`, with optional trailing mono count.
pub(crate) fn segment_tab(
    id: &'static str,
    label: &'static str,
    count: Option<usize>,
    active: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id))
        .h(px(theme::TAB_HEIGHT))
        .px_3()
        .flex()
        .items_center()
        .gap_1p5()
        .rounded(px(theme::SEGMENT_RADIUS))
        .text_size(px(theme::LABEL_SIZE))
        .cursor_pointer()
        .tab_index(0)
        .border_1()
        .border_color(gpui::transparent_black())
        .focus(theme::focus_ring)
        .when(active, |tab| {
            tab.bg(rgb(palette.raised))
                .text_color(rgb(palette.ink))
                .font_weight(FontWeight::MEDIUM)
                .shadow_sm()
        })
        .when(!active, |tab| {
            tab.text_color(rgb(palette.muted))
                .hover(|tab| tab.text_color(rgb(palette.ink)))
        })
        .child(label)
        .when_some(count, |tab, count| tab.child(count_badge(count)))
}

/// Grouped hairline-separated card shared across Settings and workspace pages.
pub(crate) fn card(rows: Vec<AnyElement>) -> Div {
    let palette = theme::palette();
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(rgb(palette.rule))
        .bg(rgb(palette.raised))
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .w_full()
                .when(index > 0, |row| {
                    row.border_t_1().border_color(rgb(palette.rule))
                })
                .child(row)
        }))
}

/// Standard two-column Settings row: title + optional description on the left, control on the right.
pub(crate) fn setting_row(
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    control: impl IntoElement,
) -> AnyElement {
    let palette = theme::palette();
    div()
        .w_full()
        .min_h(px(52.))
        .px_4()
        .py_2()
        .flex()
        .items_center()
        .gap_4()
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
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette.ink))
                        .child(label.into()),
                )
                .when_some(detail, |text, detail| {
                    text.child(
                        div()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child(detail),
                    )
                }),
        )
        .child(control)
        .into_any_element()
}

/// Single-line ellipsized text. GPUI caches a `nowrap` text measure from its first
/// layout probe, so `line_clamp(1)` keeps the ellipsis at the actual width.
pub(crate) fn text_line(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .line_clamp(1)
        .text_size(px(size))
        .text_color(rgb(color))
        .child(text.into())
}
