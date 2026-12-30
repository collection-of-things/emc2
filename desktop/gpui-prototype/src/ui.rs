//! Shared GPUI interface primitives backed by `theme` tokens.
//!
//! Every view (inbox, reader, composer, Settings, work pages) should compose
//! buttons, icon controls, segmented tabs, switches, cards and text rows from
//! this module so spacing, radii and focus behavior stay uniform.

use std::f32::consts::{FRAC_PI_2, PI};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight, IntoElement,
    MouseButton, Rgba, SharedString, Stateful, Transformation, Window, div, prelude::*, px,
    radians, relative, rgb,
};

use emc2_gpui_prototype::sidebar_layout::DesignSystem;

use crate::{motion::{self, Inert}, theme};

/// Blends two `0xRRGGBB` colors for a state change at progress `t`.
pub(crate) fn lerp_rgb(from: u32, to: u32, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let a = ((from >> shift) & 0xff) as f32;
        let b = ((to >> shift) & 0xff) as f32;
        (a + (b - a) * t).round().clamp(0.0, 255.0) as u32
    };
    rgb((mix(16) << 16) | (mix(8) << 8) | mix(0))
}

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
            theme::tooltip_shadow(theme::outline(div()))
                .px_2()
                .py_1()
                .rounded(px(theme::tooltip_radius()))
                .bg(rgb(theme::palette().raised))
                .text_color(rgb(theme::palette().ink))
                .text_size(px(theme::PREVIEW_SIZE))
                .whitespace_nowrap()
                .child(self.0),
        )
    }
}

/// Base geometry for quiet inline controls; reserves a transparent 1px border
/// so keyboard focus swaps color without shifting layout.
pub(crate) fn control_base(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .h(px(theme::CONTROL_HEIGHT))
        .flex()
        .items_center()
        .text_size(px(theme::LABEL_SIZE))
        .rounded(px(theme::control_radius()))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .when(!label.is_empty(), |button| button.child(label))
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
    id: impl Into<ElementId>,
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
                .bg(rgb(theme::hover_fill(theme::palette().raised)))
                .text_color(rgb(theme::palette().ink))
        })
        .active(|button| button.bg(rgb(theme::pressed_fill(theme::palette().raised))))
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
        .hover(move |button| button.bg(rgb(theme::hover_fill(palette.soft))))
        .active(move |button| button.bg(rgb(theme::pressed_fill(palette.soft))))
        .tab_index(0)
        .focus(theme::focus_ring)
}

#[derive(Clone, Copy)]
pub(crate) enum ActionKind {
    Primary,
    Secondary,
    Ghost,
}

/// One muted bar standing in for a line of text while content loads.
fn skeleton_bar(width: f32, height: f32) -> Div {
    div()
        .w(relative(width))
        .h(px(height))
        .flex_none()
        .rounded(px(theme::segment_radius()))
        .bg(rgb(theme::hover_fill(theme::palette().pane)))
}

/// Placeholder rows shaped like the list that is loading. They fade in, so a
/// fast response never flashes them.
pub(crate) fn skeleton_list(key: &str, row_height: f32) -> Div {
    const WIDTHS: [(f32, f32); 5] = [(0.22, 0.62), (0.16, 0.48), (0.26, 0.7), (0.19, 0.4), (0.24, 0.55)];
    let t = motion::arrive(&format!("skeleton:{key}"), motion::SKELETON);
    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .px(px(theme::row_inset() + 8.))
        .py_1p5()
        .opacity(t)
        .children((0..12).map(|row| {
            let (sender, subject) = WIDTHS[row % WIDTHS.len()];
            div()
                .w_full()
                .h(px(row_height))
                .flex()
                .items_center()
                .gap_3()
                .child(skeleton_bar(sender, 10.))
                .child(skeleton_bar(subject, 10.))
        }))
}

/// A placeholder settings row, for a card whose data is loading.
pub(crate) fn skeleton_row(key: &str) -> AnyElement {
    let t = motion::arrive(&format!("skeleton:{key}"), motion::SKELETON);
    div()
        .w_full()
        .px_4()
        .py_4()
        .flex()
        .flex_col()
        .gap_2p5()
        .opacity(t)
        .child(skeleton_bar(0.24, 10.))
        .child(skeleton_bar(0.46, 10.))
        .into_any_element()
}

/// Placeholder lines for a message or card body that is loading.
pub(crate) fn skeleton_text(key: &str) -> Div {
    let t = motion::arrive(&format!("skeleton:{key}"), motion::SKELETON);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_3()
        .py_1()
        .opacity(t)
        .children([0.92, 0.84, 0.95, 0.6, 0.0, 0.88, 0.42].map(|width| skeleton_bar(width, 10.)))
}

/// Shared look of labelled buttons. Hover and press move the fill toward the
/// ink by the same share in light and dark mode, and resting shadows come only
/// from the design system.
fn button_chrome(button: Stateful<Div>, kind: ActionKind, enabled: bool) -> Stateful<Div> {
    let palette = theme::palette();
    let (base, ink, hover, pressed) = match kind {
        ActionKind::Primary => (
            Some(palette.primary),
            palette.primary_ink,
            palette.primary_hover,
            theme::state_fill(palette.primary, 0.28),
        ),
        ActionKind::Secondary => (
            Some(palette.soft),
            palette.ink,
            theme::hover_fill(palette.soft),
            theme::pressed_fill(palette.soft),
        ),
        ActionKind::Ghost => (
            None,
            palette.nav_ink,
            theme::hover_fill(palette.raised),
            theme::pressed_fill(palette.raised),
        ),
    };
    button
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if matches!(kind, ActionKind::Primary) {
            theme::primary_radius()
        } else {
            theme::control_radius()
        }))
        .map(|button| {
            if base.is_some() {
                theme::button_frame(button)
            } else {
                // Reserved so keyboard focus only changes the color.
                button.border_1().border_color(gpui::transparent_black())
            }
        })
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ink))
        .when_some(base, |button, base| button.bg(theme::fill(base)))
        .focus(theme::focus_ring)
        .map(|button| {
            if enabled {
                keep_pointer_focus(button)
                    .cursor_pointer()
                    .hover(move |button| button.bg(theme::fill(hover)))
                    .active(move |button| button.bg(theme::fill(pressed)))
            } else {
                button.opacity(0.5).cursor_default()
            }
        })
}

/// Labelled form action button: filled primary, quiet tonal secondary, or borderless ghost.
pub(crate) fn action_button(
    id: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    kind: ActionKind,
    enabled: bool,
) -> Stateful<Div> {
    button_chrome(div().id(id).track_focus(focus), kind, enabled)
        .h(px(theme::FIELD_HEIGHT))
        .px_4()
        .text_size(px(theme::LABEL_SIZE))
        .child(label)
}

/// Compact inline action button for Settings cards, editors and Agent review.
pub(crate) fn compact_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ActionKind,
    enabled: bool,
) -> Stateful<Div> {
    button_chrome(div().id(id.into()).tab_index(0), kind, enabled)
        .h(px(theme::CONTROL_HEIGHT))
        .px_3()
        .flex_none()
        .text_size(px(theme::PREVIEW_SIZE))
        .child(label.into())
}

/// Compact pill badge for status labels and scopes.
pub(crate) fn status_pill(label: impl Into<SharedString>, active: bool) -> Div {
    let palette = theme::palette();
    div()
        .h(px(22.))
        .px_2()
        .flex_none()
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(if active {
            palette.selected
        } else {
            palette.soft
        }))
        .text_size(px(theme::META_SIZE + 1.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if active {
            palette.accent
        } else {
            palette.muted
        }))
        .child(label.into())
}

/// Selectable chip for multi-select category/scope filters in Settings.
pub(crate) fn toggle_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    let elem_id = id.into();
    let t = motion::toggle(&format!("chip:{elem_id}"), selected);
    let rest = lerp_rgb(palette.soft, palette.selected, t);
    let mut edge: gpui::Hsla = rgb(palette.accent).into();
    edge.a = t;
    keep_pointer_focus(div().id(elem_id))
        .h(px(theme::CONTROL_HEIGHT))
        .px_3()
        .flex()
        .items_center()
        .rounded(px(theme::control_radius()))
        .border_1()
        .border_color(edge)
        .bg(rest)
        .text_size(px(theme::PREVIEW_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(lerp_rgb(palette.muted, palette.ink, t))
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .hover(move |chip| {
            chip.bg(rgb(theme::hover_fill(if selected {
                palette.selected
            } else {
                palette.soft
            })))
            .text_color(rgb(palette.ink))
        })
        .child(label.into())
}

/// Sub-section heading inside Settings pages.
pub(crate) fn section_heading(title: &'static str) -> Div {
    let palette = theme::palette();
    div()
        .pt_2()
        .text_size(px(theme::PREVIEW_SIZE))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette.muted))
        .child(title)
}

/// Inline status or error feedback banner for Settings and Agent review.
pub(crate) fn feedback_banner(message: impl Into<SharedString>, is_error: bool) -> Div {
    let palette = theme::palette();
    let ink = if is_error {
        palette.danger
    } else {
        palette.accent
    };
    div()
        .w_full()
        .px_3()
        .py_2()
        .rounded(px(theme::control_radius()))
        .border_1()
        .border_color(rgb(if is_error {
            palette.danger
        } else {
            palette.rule
        }))
        .bg(rgb(palette.raised))
        .text_size(px(theme::PREVIEW_SIZE))
        .text_color(rgb(ink))
        .child(message.into())
}

/// Floating bottom-right red error toast for transient sync or refresh failures.
/// `t` is how far it has arrived: it rises from the corner and sinks back.
pub(crate) fn error_toast(
    id: impl Into<ElementId>,
    message: impl Into<SharedString>,
    action: Option<AnyElement>,
    t: f32,
) -> Stateful<Div> {
    let palette = theme::palette();
    let surface = lerp_rgb(palette.raised, palette.danger, 0.14);
    div()
        .id(id)
        .occlude()
        .absolute()
        .right(px(14.))
        .bottom(px(14. - motion::travel(14., t)))
        .opacity(t)
        .max_w(px(360.))
        .px_3()
        .py_2()
        .map(theme::outline)
        .rounded(px(theme::control_radius()))
        .border_color(rgb(palette.danger))
        .bg(surface)
        .map(theme::menu_shadow)
        .flex()
        .items_center()
        .gap_2p5()
        .child(
            div()
                .flex_none()
                .w(px(8.))
                .h(px(8.))
                .rounded_full()
                .bg(rgb(palette.danger)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(theme::PREVIEW_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.danger))
                .child(message.into()),
        )
        .when_some(action, |toast, action| toast.child(action))
}

/// Compact mono count label for sidebar rows, tabs and section headings.
pub(crate) fn count_badge(count: usize) -> Div {
    div()
        .flex_none()
        .font_family(theme::META_FONT)
        .text_size(px(theme::META_SIZE))
        .line_height(px(16.))
        .text_color(rgb(theme::palette().muted))
        .child(count.to_string())
}

/// Plain muted shortcut hint without a keycap border or background.
#[allow(dead_code)]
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

/// On/off toggle switch; the knob slides and the track takes the accent color.
pub(crate) fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    const KNOB: f32 = 14.;
    let palette = theme::palette();
    let elem_id = id.into();
    let key = format!("switch:{elem_id}");
    let t = motion::toggle(&key, on);
    let slid = motion::slide(&key, f32::from(u8::from(on)), motion::PRESS);
    // The knob leans into its travel, then settles back to a circle.
    let knob_width = KNOB + motion::travel(3., 0.) * (PI * t).sin();
    let travel = theme::SWITCH_WIDTH - 2. - 4. - knob_width;
    keep_pointer_focus(div().id(elem_id))
        .flex_none()
        .w(px(theme::SWITCH_WIDTH))
        .h(px(theme::SWITCH_HEIGHT))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded(px(if theme::design_system() == DesignSystem::Brutalist {
            0.
        } else {
            theme::SWITCH_HEIGHT / 2.
        }))
        .cursor_pointer()
        .tab_index(0)
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(lerp_rgb(palette.control_border, palette.primary, t))
        .focus(theme::focus_ring)
        .child(
            div()
                .ml(px(travel * slid))
                .w(px(knob_width))
                .h(px(KNOB))
                .rounded(px(if theme::design_system() == DesignSystem::Brutalist {
                    0.
                } else {
                    KNOB / 2.
                }))
                .bg(lerp_rgb(palette.pane, palette.primary_ink, t)),
        )
}

/// One option of a [`segmented_group`], built with [`segment_tab`].
pub(crate) struct Segment {
    key: String,
    active: bool,
    tab: Stateful<Div>,
}

impl Segment {
    /// Adjusts the tab element, for example to disable it.
    pub(crate) fn map_tab(mut self, change: impl FnOnce(Stateful<Div>) -> Stateful<Div>) -> Self {
        self.tab = change(self.tab);
        self
    }

    pub(crate) fn on_click(
        self,
        listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.map_tab(|tab| tab.on_click(listener))
    }
}

/// The trough shared by segmented controls. The active pill is lighter than
/// the trough in both modes and never needs a shadow or border to read.
fn segment_trough() -> Div {
    div()
        .relative()
        .flex()
        .flex_none()
        .p(px(2.))
        .rounded(px(theme::control_radius()))
        .bg(rgb(theme::segment_track()))
        .when(theme::design_system() != DesignSystem::Minimal, theme::outline)
}

/// The raised pill behind the active option.
fn segment_indicator(left: f32, width: f32) -> Div {
    div()
        .absolute()
        .top(px(2.))
        .bottom(px(2.))
        .left(px(left))
        .w(px(width))
        .rounded(px(theme::segment_radius()))
        .bg(theme::fill(theme::segment_pill()))
        .when(theme::design_system() != DesignSystem::Minimal, |pill| {
            theme::outline(pill).shadow(theme::button_shadows(theme::palette()))
        })
}

/// Container for mutually exclusive options (Settings and work pages). The
/// active pill slides to the chosen option at its painted position and width.
pub(crate) fn segmented_group(segments: impl IntoIterator<Item = Segment>) -> Div {
    let segments: Vec<Segment> = segments.into_iter().collect();
    let Some(group) = segments.first().map(|first| format!("segments:{}", first.key)) else {
        return div();
    };
    let pill = segments
        .iter()
        .find(|segment| segment.active)
        .and_then(|segment| motion::measured(&segment.key))
        .zip(motion::measured(&group))
        .map(|((x, width), (origin, _))| {
            segment_indicator(
                motion::slide(&format!("{group}:x"), x - origin, motion::MOVE),
                motion::slide(&format!("{group}:w"), width, motion::MOVE),
            )
        });
    let unmeasured = pill.is_none();
    segment_trough()
        .child(motion::measure(group))
        .children(pill)
        .children(segments.into_iter().map(|segment| {
            segment
                .tab
                // The first frame has no positions yet, so the tab fills itself.
                .when(unmeasured && segment.active, |tab| {
                    tab.bg(theme::fill(theme::segment_pill()))
                })
                .child(motion::measure(segment.key))
        }))
}

/// Segmented control with equal slots, for tabs that also carry counts.
pub(crate) fn sliding_segmented_tabs(
    group_id: &'static str,
    active_index: usize,
    slot_width: f32,
    tabs: Vec<Stateful<Div>>,
) -> Div {
    let slot = motion::slide(group_id, active_index as f32, motion::MOVE);
    segment_trough()
        .child(segment_indicator(2. + slot * slot_width, slot_width))
        .children(tabs)
}

/// One fixed-width slot inside `sliding_segmented_tabs` whose background stays transparent so the
/// gliding indicator pill shows behind it.
pub(crate) fn sliding_segment_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    active: bool,
    slot_width: f32,
) -> Stateful<Div> {
    segment_slot(id.into(), label.into(), count, active)
        .w(px(slot_width))
        .justify_center()
        .text_size(px(theme::PREVIEW_SIZE))
}

/// A tab label over the pill. One weight for every state keeps the options
/// from shifting sideways when the selection changes.
fn segment_slot(id: ElementId, label: SharedString, count: Option<usize>, active: bool) -> Stateful<Div> {
    let palette = theme::palette();
    let t = motion::toggle(&format!("segment:{id}"), active);
    keep_pointer_focus(div().id(id))
        .relative()
        .h(px(theme::TAB_HEIGHT))
        .flex()
        .items_center()
        .gap_1p5()
        .rounded(px(theme::segment_radius()))
        .border_1()
        .border_color(gpui::transparent_black())
        .font_weight(FontWeight::MEDIUM)
        .text_color(lerp_rgb(palette.muted, palette.ink, t))
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .hover(move |tab| tab.text_color(rgb(palette.ink)))
        .child(label)
        .when_some(count, |tab, count| tab.child(count_badge(count)))
}

/// Slides and fades a tab's panel in from the side the selection moved from.
pub(crate) fn animated_tab_body(
    group_id: &'static str,
    active_index: usize,
    body: Div,
) -> AnyElement {
    let position = motion::tween(
        &format!("{group_id}:body"),
        active_index as f32,
        motion::MOVE,
    );
    let offset = (active_index as f32 - position).clamp(-1., 1.);
    if offset == 0. {
        return body.into_any_element();
    }
    body.opacity(1. - offset.abs())
        .relative()
        .left(px(offset.signum() * motion::travel(12., 1. - offset.abs())))
        .into_any_element()
}

/// One option inside `segmented_group`, with an optional trailing mono count.
pub(crate) fn segment_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    active: bool,
) -> Segment {
    let id = id.into();
    Segment {
        key: format!("segment-box:{id}"),
        active,
        tab: segment_slot(id, label.into(), count, active)
            .px_3()
            .text_size(px(theme::LABEL_SIZE)),
    }
}

/// Grouped hairline-separated card shared across Settings and workspace pages.
pub(crate) fn card(rows: Vec<AnyElement>) -> Div {
    theme::surface(card_rows(rows)).overflow_hidden()
}

/// The hairline-separated rows of a [`card`] without its surface, for a group
/// that is revealed inside another card.
pub(crate) fn card_rows(rows: Vec<AnyElement>) -> Div {
    let palette = theme::palette();
    div()
        .w_full()
        .flex()
        .flex_col()
        // Flex column wrappers avoid Taffy 0.9 block `ComputeSize` probes
        // calling `perform_child_layout` and clobbering flex row widths.
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .w_full()
                .flex()
                .flex_col()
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
    let label: SharedString = label.into();
    div()
        .debug_selector(|| format!("setting-row:{label}"))
        .w_full()
        .min_h(px(52.))
        .px_4()
        .py_2()
        .flex()
        .items_center()
        .justify_between()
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
                        .child(label),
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

/// Full-pane centered empty state with a 40px neutral icon circle, centered title
/// and muted body copy.
pub(crate) fn empty_state(
    icon: &'static str,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
) -> Div {
    empty_state_with_actions(icon, title, body, std::iter::empty::<AnyElement>())
}

/// Full-pane centered empty state with one or more optional action buttons beneath
/// the copy.
pub(crate) fn empty_state_with_actions(
    icon: &'static str,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let palette = theme::palette();
    let actions: Vec<AnyElement> = actions.into_iter().collect();
    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .px_6()
        .pb_10()
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .py_6()
                .gap_2()
                .child(
                    div()
                        .size(px(52.))
                        .mb_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .map(theme::surface)
                        .rounded(px(theme::dialog_radius()))
                        .child(
                            theme::icon(icon)
                                .size(px(24.))
                                .text_color(lerp_rgb(palette.muted, palette.ink, 0.35)),
                        ),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(theme::BODY_SIZE + 1.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.ink))
                        .child(title.into()),
                )
                .child(
                    div()
                        .max_w(px(360.))
                        .text_center()
                        .text_size(px(theme::LABEL_SIZE))
                        .text_color(rgb(palette.muted))
                        .child(body.into()),
                )
                .when(!actions.is_empty(), |stack| {
                    stack.child(
                        div()
                            .pt_2()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .children(actions),
                    )
                }),
        )
}

/// Fades a Mac window-control glyph in while the pointer is over the group.
#[cfg(not(target_os = "macos"))]
pub(crate) fn traffic_light_glyph(id: &'static str, icon: &'static str, ink: u32, hovered: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .opacity(motion::toggle(&format!("traffic-glyph:{id}"), hovered))
        .child(theme::icon(icon).size(px(8.)).text_color(rgb(ink)))
}

/// Slides the navigation sidebar open and shut. Its controls unmount once it
/// has closed, so hidden buttons never stay in the keyboard tab order.
pub(crate) fn animated_sidebar<R: IntoElement>(
    open: bool,
    width: f32,
    rail: impl FnOnce() -> R,
) -> AnyElement {
    let Some(t) = motion::panel("sidebar-rail", open) else {
        return div().w(px(0.)).flex_none().h_full().into_any_element();
    };
    div()
        .relative()
        .w(px(width * motion::grow(t)))
        .flex_none()
        .h_full()
        .overflow_hidden()
        .opacity(t)
        .child(rail())
        .inert(!open)
        .into_any_element()
}

/// Folds a sidebar section open and shut.
pub(crate) fn animated_section(
    id: impl Into<ElementId>,
    open: bool,
    body: impl FnOnce() -> Div,
) -> AnyElement {
    motion::collapse(&format!("section:{}", id.into()), open, body)
}

/// Chevron for expandable disclosures: turns 90 degrees between closed and open.
pub(crate) fn disclosure_chevron(
    id: impl Into<ElementId>,
    open: bool,
    color: u32,
) -> AnyElement {
    turning_icon("chevron-right", format!("disclosure:{}", id.into()), open, FRAC_PI_2, color)
}

/// Chevron for dropdown triggers: turns 180 degrees between closed and open.
pub(crate) fn dropdown_chevron(
    id: impl Into<ElementId>,
    open: bool,
    color: u32,
) -> AnyElement {
    turning_icon("chevron", format!("dropdown:{}", id.into()), open, PI, color)
}

fn turning_icon(icon: &'static str, key: String, open: bool, turn: f32, color: u32) -> AnyElement {
    let t = motion::slide(&key, f32::from(u8::from(open)), motion::MOVE);
    theme::icon(icon)
        .size(px(12.))
        .text_color(rgb(color))
        .with_transformation(Transformation::rotate(radians(turn * t)))
        .into_any_element()
}

/// Select trigger with a tonal fill and a chevron that turns while it is open.
pub(crate) fn dropdown_trigger(
    id: impl Into<ElementId>,
    chevron_id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    open: bool,
    enabled: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    let chevron_color = if open { palette.accent } else { palette.muted };
    div()
        .id(id.into())
        .h(px(theme::CONTROL_HEIGHT))
        .min_w(px(136.))
        .px_3()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded(px(theme::control_radius()))
        .map(|trigger| {
            if theme::design_system() == DesignSystem::Minimal {
                trigger.border_1().border_color(gpui::transparent_black())
            } else {
                theme::outline(trigger)
            }
        })
        .bg(theme::fill(if open {
            theme::hover_fill(palette.soft)
        } else {
            palette.soft
        }))
        .text_size(px(theme::LABEL_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette.ink))
        .tab_index(0)
        .focus(theme::focus_ring)
        .child(div().truncate().child(label.into()))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(dropdown_chevron(chevron_id, open, chevron_color)),
        )
        .map(|button| {
            if enabled {
                keep_pointer_focus(button)
                    .cursor_pointer()
                    .hover(move |button| button.bg(theme::fill(theme::hover_fill(palette.soft))))
                    .active(move |button| button.bg(theme::fill(theme::pressed_fill(palette.soft))))
            } else {
                button.opacity(0.5).cursor_default()
            }
        })
}

/// Options under a [`dropdown_trigger`]. Mount it with [`motion::Reveal`] so it
/// grows out of the trigger and folds back into it.
pub(crate) fn menu_surface(items: Vec<AnyElement>) -> Div {
    theme::outline(div())
        .w_full()
        .p_1()
        .rounded(px(theme::card_radius()))
        .bg(rgb(theme::palette().raised))
        .flex()
        .flex_col()
        .gap_0p5()
        .children(items)
}

/// Selectable option row inside `menu_surface` with hover highlight and active check.
pub(crate) fn dropdown_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id.into()))
        .w_full()
        .px_2p5()
        .py_1p5()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .rounded(px(theme::segment_radius()))
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .focus(theme::focus_ring)
        .cursor_pointer()
        .bg(if selected {
            rgb(palette.selected).into()
        } else {
            gpui::transparent_black()
        })
        .hover(move |row| {
            row.bg(rgb(if selected {
                palette.selected
            } else {
                palette.control_hover
            }))
        })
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
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(palette.ink))
                        .child(label.into()),
                )
                .when_some(detail, |col, detail| {
                    col.child(
                        div()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child(detail),
                    )
                }),
        )
        .when(selected, |row| {
            row.child(
                theme::icon("check")
                    .size(px(14.))
                    .flex_none()
                    .text_color(rgb(palette.accent)),
            )
        })
}

/// Body of a disclosure inside a Settings card.
pub(crate) fn disclosure_body(content: impl IntoElement) -> Div {
    let palette = theme::palette();
    div()
        .w_full()
        .flex()
        .flex_col()
        .px_4()
        .py_3()
        .border_t_1()
        .border_color(rgb(palette.rule))
        .bg(rgb(palette.soft))
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerp_rgb_interpolates_endpoints_and_midpoint() {
        assert_eq!(lerp_rgb(0x000000, 0xffffff, 0.0), rgb(0x000000));
        assert_eq!(lerp_rgb(0x000000, 0xffffff, 1.0), rgb(0xffffff));
        assert_eq!(lerp_rgb(0x000000, 0xfe8040, 0.5), rgb(0x7f4020));
    }
}
