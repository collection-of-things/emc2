//! Shared GPUI interface primitives backed by `theme` tokens.
//!
//! Every view (inbox, reader, composer, Settings, work pages) should compose
//! buttons, icon controls, segmented tabs, switches, cards and text rows from
//! this module so spacing, radii and focus behavior stay uniform.

use std::{
    collections::HashMap,
    f32::consts::FRAC_PI_2,
    f32::consts::PI,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, ElementId, FocusHandle, FontWeight,
    IntoElement, MouseButton, Rgba, SharedString, Stateful, Transformation, Window, div,
    ease_out_quint, prelude::*, px, radians, rgb,
};

use emc2_gpui_prototype::sidebar_layout::DesignSystem;

use crate::theme;

const SWITCH_ANIMATION_MS: u64 = 240;
const SEGMENT_ANIMATION_MS: u64 = 200;
const DISCLOSURE_ANIMATION_MS: u64 = 180;
const DROPDOWN_ANIMATION_MS: u64 = 180;
const REVEAL_ANIMATION_MS: u64 = 200;
const TRAFFIC_GLYPH_ANIMATION_MS: u64 = 140;
pub(crate) const SIDEBAR_ANIMATION_MS: u64 = 220;
/// Frame-pump window long enough to drive any one-shot UI animation to completion.
pub(crate) const ANIMATION_PUMP_MS: u64 = 280;

static TOGGLE_TRANSITIONS: LazyLock<Mutex<HashMap<String, (bool, u64)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static INDEX_TRANSITIONS: LazyLock<Mutex<HashMap<String, (usize, usize, u64)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Tracks active-index changes for multi-option controls (e.g. Today's Open/Waiting/Completed
/// switcher) so an indicator pill can glide smoothly from the previous slot to the next one
/// while staying still on initial mount or when animations are disabled.
fn index_transition(key: &str, active_index: usize) -> Option<(usize, u64)> {
    index_transition_with(key, active_index, theme::animations_enabled())
}

fn index_transition_with(key: &str, active_index: usize, enabled: bool) -> Option<(usize, u64)> {
    let mut map = INDEX_TRANSITIONS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if map.len() > 256 && !map.contains_key(key) {
        map.clear();
    }
    match map.get_mut(key) {
        Some((prev_from, current, generation)) => {
            if !enabled {
                *prev_from = active_index;
                *current = active_index;
                *generation = 0;
                return None;
            }
            if *current != active_index {
                *prev_from = *current;
                *current = active_index;
                *generation = generation.saturating_add(1);
                Some((*prev_from, *generation))
            } else if *generation > 0 {
                Some((*prev_from, *generation))
            } else {
                None
            }
        }
        None => {
            map.insert(key.to_owned(), (active_index, active_index, 0));
            None
        }
    }
}

/// Smooth cubic ease-out curve that keeps mid-flight switch travel clearly visible.
fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Tracks boolean state transitions by control key so controls animate smoothly
/// on every user toggle while staying still on initial mount and when animations
/// are turned off globally.
fn toggle_transition(key: &str, state: bool) -> Option<u64> {
    toggle_transition_with(key, state, theme::animations_enabled())
}

fn toggle_transition_with(key: &str, state: bool, enabled: bool) -> Option<u64> {
    let mut map = TOGGLE_TRANSITIONS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if map.len() > 512 && !map.contains_key(key) {
        map.clear();
    }
    match map.get_mut(key) {
        Some((prev, generation)) => {
            if !enabled {
                *prev = state;
                *generation = 0;
                return None;
            }
            if *prev != state {
                *prev = state;
                *generation = generation.saturating_add(1);
            }
            (*generation > 0).then_some(*generation)
        }
        None => {
            map.insert(key.to_string(), (state, 0));
            None
        }
    }
}

fn lerp_rgb(from: u32, to: u32, t: f32) -> Rgba {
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
        .active(|button| button.opacity(0.8))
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
        .active(|button| button.opacity(0.82))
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
    let system = theme::design_system();
    let ctrl_radius = theme::control_radius();
    let (bg, ink, hover, radius) = match kind {
        ActionKind::Primary => (
            Some(palette.primary),
            palette.primary_ink,
            palette.primary_hover,
            if system == DesignSystem::Minimal {
                theme::PRIMARY_RADIUS
            } else {
                ctrl_radius
            },
        ),
        ActionKind::Secondary => (
            Some(palette.soft),
            palette.ink,
            palette.control_hover,
            ctrl_radius,
        ),
        ActionKind::Ghost => (None, palette.nav_ink, palette.selected, ctrl_radius),
    };
    let is_primary = matches!(kind, ActionKind::Primary);
    let has_styled_chrome = !matches!(kind, ActionKind::Ghost) && system != DesignSystem::Minimal;
    div()
        .id(id)
        .h(px(theme::FIELD_HEIGHT))
        .px_4()
        .flex()
        .items_center()
        .rounded(px(radius))
        .when(has_styled_chrome && system == DesignSystem::Brutalist, |b| b.border_2())
        .when(!(has_styled_chrome && system == DesignSystem::Brutalist), |b| b.border_1())
        .border_color(if has_styled_chrome {
            theme::surface_border(palette)
        } else {
            gpui::transparent_black()
        })
        .when(has_styled_chrome, |b| {
            b.shadow(theme::button_shadows(palette, is_primary))
        })
        .text_size(px(theme::LABEL_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ink))
        .when_some(bg, |button, bg| {
            if system == DesignSystem::Glass && !is_primary {
                button.bg(theme::glass_fill(bg, if theme::is_dark() { 0xb0 } else { 0xd0 }))
            } else {
                button.bg(rgb(bg))
            }
        })
        .track_focus(focus)
        .focus(theme::focus_ring)
        .child(label)
        .map(|button| {
            if enabled {
                keep_pointer_focus(button)
                    .cursor_pointer()
                    .hover(move |button| button.bg(rgb(hover)))
                    .active(|button| button.opacity(0.84))
            } else {
                button.opacity(0.55).cursor_default()
            }
        })
}

/// Compact inline action button for Settings cards, editors and Agent review.
/// Uses tonal secondary fill with no resting border and `PRIMARY_RADIUS` for primary actions.
pub(crate) fn compact_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ActionKind,
    enabled: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    let system = theme::design_system();
    let ctrl_radius = theme::control_radius();
    let (bg, ink, hover, radius) = match kind {
        ActionKind::Primary => (
            Some(palette.primary),
            palette.primary_ink,
            palette.primary_hover,
            if system == DesignSystem::Minimal {
                theme::PRIMARY_RADIUS
            } else {
                ctrl_radius
            },
        ),
        ActionKind::Secondary => (
            Some(palette.soft),
            palette.ink,
            palette.control_hover,
            ctrl_radius,
        ),
        ActionKind::Ghost => (None, palette.nav_ink, palette.selected, ctrl_radius),
    };
    let is_primary = matches!(kind, ActionKind::Primary);
    let has_styled_chrome = !matches!(kind, ActionKind::Ghost) && system != DesignSystem::Minimal;
    div()
        .id(id.into())
        .h(px(theme::CONTROL_HEIGHT))
        .px_3()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .when(has_styled_chrome && system == DesignSystem::Brutalist, |b| b.border_2())
        .when(!(has_styled_chrome && system == DesignSystem::Brutalist), |b| b.border_1())
        .border_color(if has_styled_chrome {
            theme::surface_border(palette)
        } else {
            gpui::transparent_black()
        })
        .when(has_styled_chrome, |b| {
            b.shadow(theme::button_shadows(palette, is_primary))
        })
        .text_size(px(theme::PREVIEW_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ink))
        .when_some(bg, |button, bg| {
            if system == DesignSystem::Glass && !is_primary {
                button.bg(theme::glass_fill(bg, if theme::is_dark() { 0xb0 } else { 0xd0 }))
            } else {
                button.bg(rgb(bg))
            }
        })
        .tab_index(0)
        .focus(theme::focus_ring)
        .child(label.into())
        .map(|button| {
            if enabled {
                keep_pointer_focus(button)
                    .cursor_pointer()
                    .hover(move |button| button.bg(rgb(hover)))
                    .active(|button| button.opacity(0.84))
            } else {
                button.opacity(0.55).cursor_default()
            }
        })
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
    let key = format!("chip:{elem_id}");
    let label_str = label.into();
    let from_bg = if selected {
        palette.soft
    } else {
        palette.selected
    };
    let to_bg = if selected {
        palette.selected
    } else {
        palette.soft
    };
    let from_text = if selected { palette.muted } else { palette.ink };
    let to_text = if selected { palette.ink } else { palette.muted };
    let body: AnyElement = if let Some(generation) = toggle_transition(&key, selected) {
        let anim_id = ElementId::Name(format!("{key}:anim:{generation}").into());
        div()
            .h_full()
            .px_3()
            .flex()
            .items_center()
            .rounded(px(theme::CONTROL_RADIUS))
            .border_1()
            .font_weight(if selected {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .child(label_str)
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(SEGMENT_ANIMATION_MS))
                    .with_easing(ease_out_cubic),
                move |chip, delta| {
                    let border_from = if selected { palette.soft } else { palette.accent };
                    let border_to = if selected { palette.accent } else { palette.soft };
                    chip.bg(lerp_rgb(from_bg, to_bg, delta))
                        .text_color(lerp_rgb(from_text, to_text, delta))
                        .border_color(if !selected && delta >= 0.99 {
                            gpui::transparent_black()
                        } else {
                            lerp_rgb(border_from, border_to, delta).into()
                        })
                },
            )
            .into_any_element()
    } else {
        div()
            .h_full()
            .px_3()
            .flex()
            .items_center()
            .rounded(px(theme::CONTROL_RADIUS))
            .border_1()
            .border_color(if selected {
                rgb(palette.accent).into()
            } else {
                gpui::transparent_black()
            })
            .bg(rgb(to_bg))
            .font_weight(if selected {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(to_text))
            .hover(move |chip| {
                if selected {
                    chip
                } else {
                    chip.bg(rgb(palette.control_hover))
                        .text_color(rgb(palette.ink))
                }
            })
            .child(label_str)
            .into_any_element()
    };

    keep_pointer_focus(div().id(elem_id))
        .h(px(theme::CONTROL_HEIGHT))
        .flex()
        .items_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(theme::PREVIEW_SIZE))
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .child(body)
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
        .rounded(px(theme::CONTROL_RADIUS))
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
pub(crate) fn error_toast(
    id: impl Into<ElementId>,
    message: impl Into<SharedString>,
    action: Option<AnyElement>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let system = theme::design_system();
    let surface = lerp_rgb(palette.raised, palette.danger, 0.14);
    div()
        .id(id)
        .occlude()
        .absolute()
        .right(px(14.))
        .bottom(px(14.))
        .max_w(px(360.))
        .px_3()
        .py_2()
        .rounded(px(theme::control_radius()))
        .when(system == DesignSystem::Brutalist, |t| t.border_2())
        .when(system != DesignSystem::Brutalist, |t| t.border_1())
        .border_color(rgb(palette.danger))
        .bg(surface)
        .shadow_lg()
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

/// On/off toggle switch; knob slides smoothly and track interpolates accent color on toggle.
pub(crate) fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let palette = theme::palette();
    let elem_id = id.into();
    let key = format!("switch:{elem_id}");
    let travel = (theme::SWITCH_WIDTH - 2. - 4. - 14.).max(0.);
    let from_track = if on {
        palette.control_border
    } else {
        palette.primary
    };
    let to_track = if on {
        palette.primary
    } else {
        palette.control_border
    };
    let from_knob = if on { palette.pane } else { palette.primary_ink };
    let to_knob = if on { palette.primary_ink } else { palette.pane };

    let inner: AnyElement = if let Some(generation) = toggle_transition(&key, on) {
        let anim_id = ElementId::Name(format!("{key}:anim:{generation}").into());
        div()
            .size_full()
            .p(px(2.))
            .flex()
            .items_center()
            .rounded_full()
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(SWITCH_ANIMATION_MS))
                    .with_easing(ease_out_cubic),
                move |track, delta| {
                    let knob_w = 14. + 3. * (PI * delta).sin();
                    let available = (travel - (knob_w - 14.)).max(0.);
                    let offset = if on {
                        available * delta
                    } else {
                        available * (1. - delta)
                    };
                    track
                        .bg(lerp_rgb(from_track, to_track, delta))
                        .child(
                            div()
                                .ml(px(offset))
                                .w(px(knob_w))
                                .h(px(14.))
                                .rounded_full()
                                .shadow_xs()
                                .bg(lerp_rgb(from_knob, to_knob, delta)),
                        )
                },
            )
            .into_any_element()
    } else {
        div()
            .size_full()
            .p(px(2.))
            .flex()
            .items_center()
            .rounded_full()
            .bg(rgb(to_track))
            .child(
                div()
                    .ml(px(if on { travel } else { 0. }))
                    .size(px(14.))
                    .rounded_full()
                    .shadow_xs()
                    .bg(rgb(to_knob)),
            )
            .into_any_element()
    };

    keep_pointer_focus(div().id(elem_id))
        .flex_none()
        .w(px(theme::SWITCH_WIDTH))
        .h(px(theme::SWITCH_HEIGHT))
        .rounded_full()
        .cursor_pointer()
        .tab_index(0)
        .border_1()
        .border_color(gpui::transparent_black())
        .focus(theme::focus_ring)
        .active(|track| track.opacity(0.88))
        .child(inner)
}

/// Container for mutually exclusive segmented options (Settings and work pages).
pub(crate) fn segmented_group(children: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    let palette = theme::palette();
    let system = theme::design_system();
    let base_bg = if theme::is_dark() {
        palette.pane
    } else {
        palette.soft
    };
    div()
        .flex()
        .flex_none()
        .p(px(2.))
        .gap_0p5()
        .rounded(px(theme::control_radius()))
        .when(system == DesignSystem::Brutalist, |g| g.border_2())
        .when(system != DesignSystem::Brutalist, |g| g.border_1())
        .border_color(theme::surface_border(palette))
        .bg(if system == DesignSystem::Glass {
            theme::glass_fill(base_bg, if theme::is_dark() { 0x99 } else { 0xc0 })
        } else {
            rgb(base_bg).into()
        })
        .children(children)
}

/// Segmented control with a gliding active indicator pill that slides smoothly between slots.
pub(crate) fn sliding_segmented_tabs(
    group_id: &'static str,
    active_index: usize,
    slot_width: f32,
    tabs: Vec<Stateful<Div>>,
) -> Div {
    let palette = theme::palette();
    let system = theme::design_system();
    let base_bg = if theme::is_dark() {
        palette.pane
    } else {
        palette.soft
    };
    let pill_bg = if theme::is_dark() {
        palette.soft
    } else {
        palette.raised
    };
    let target_x = 2. + active_index as f32 * slot_width;
    let transition = index_transition(group_id, active_index);
    let indicator: AnyElement = if let Some((prev_index, generation)) = transition {
        let from_x = 2. + prev_index as f32 * slot_width;
        let anim_id = ElementId::Name(format!("{group_id}:slide:{generation}").into());
        div()
            .absolute()
            .top(px(2.))
            .bottom(px(2.))
            .w(px(slot_width))
            .rounded(px(theme::segment_radius()))
            .border_1()
            .border_color(theme::surface_border(palette))
            .bg(if system == DesignSystem::Glass {
                theme::glass_fill(pill_bg, if theme::is_dark() { 0xc8 } else { 0xe6 })
            } else {
                rgb(pill_bg).into()
            })
            .shadow(if system == DesignSystem::Minimal {
                Vec::new()
            } else {
                theme::button_shadows(palette, false)
            })
            .when(system == DesignSystem::Minimal, |el| el.shadow_sm())
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(SWITCH_ANIMATION_MS))
                    .with_easing(ease_out_cubic),
                move |pill, delta| {
                    let x = from_x + (target_x - from_x) * delta;
                    pill.left(px(x))
                },
            )
            .into_any_element()
    } else {
        div()
            .absolute()
            .top(px(2.))
            .bottom(px(2.))
            .left(px(target_x))
            .w(px(slot_width))
            .rounded(px(theme::segment_radius()))
            .border_1()
            .border_color(theme::surface_border(palette))
            .bg(if system == DesignSystem::Glass {
                theme::glass_fill(pill_bg, if theme::is_dark() { 0xc8 } else { 0xe6 })
            } else {
                rgb(pill_bg).into()
            })
            .shadow(if system == DesignSystem::Minimal {
                Vec::new()
            } else {
                theme::button_shadows(palette, false)
            })
            .when(system == DesignSystem::Minimal, |el| el.shadow_sm())
            .into_any_element()
    };

    div()
        .relative()
        .flex()
        .flex_none()
        .p(px(2.))
        .rounded(px(theme::control_radius()))
        .when(system == DesignSystem::Brutalist, |g| g.border_2())
        .when(system != DesignSystem::Brutalist, |g| g.border_1())
        .border_color(theme::surface_border(palette))
        .bg(if system == DesignSystem::Glass {
            theme::glass_fill(base_bg, if theme::is_dark() { 0x99 } else { 0xc0 })
        } else {
            rgb(base_bg).into()
        })
        .child(indicator)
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
    let palette = theme::palette();
    keep_pointer_focus(div().id(id.into()))
        .relative()
        .w(px(slot_width))
        .h(px(theme::TAB_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .gap_1p5()
        .rounded(px(theme::segment_radius()))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(theme::PREVIEW_SIZE))
        .font_weight(if active {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(rgb(if active { palette.ink } else { palette.muted }))
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .when(!active, |tab| {
            tab.hover(|tab| tab.text_color(rgb(palette.ink)))
        })
        .child(label.into())
        .when_some(count, |tab, count| tab.child(count_badge(count)))
}

/// Subtle directional slide + fade transition when switching tab panels (e.g. Today tabs).
pub(crate) fn animated_tab_body(
    group_id: &'static str,
    active_index: usize,
    body: Div,
) -> AnyElement {
    if let Some((prev_index, generation)) = index_transition(group_id, active_index) {
        let dir = if active_index >= prev_index { 1.0_f32 } else { -1.0_f32 };
        let anim_id = ElementId::Name(format!("{group_id}:body:{generation}").into());
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(body)
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(REVEAL_ANIMATION_MS))
                    .with_easing(ease_out_cubic),
                move |el, delta| {
                    el.opacity(0.3 + 0.7 * delta)
                        .ml(px(dir * 12. * (1. - delta)))
                },
            )
            .into_any_element()
    } else {
        body.into_any_element()
    }
}

/// One option inside `segmented_group`, with optional trailing mono count and smooth activation.
pub(crate) fn segment_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    active: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    let elem_id = id.into();
    let key = format!("segment:{elem_id}");
    let transition = toggle_transition(&key, active);
    let label_str = label.into();
    let pill_bg = if theme::is_dark() {
        palette.soft
    } else {
        palette.raised
    };
    let pill_border = if theme::is_dark() {
        palette.quiet_border
    } else {
        palette.rule
    };
    let body: AnyElement = if active {
        if let Some(generation) = transition {
            let anim_id = ElementId::Name(format!("{key}:anim:{generation}").into());
            div()
                .h_full()
                .px_3()
                .flex()
                .items_center()
                .gap_1p5()
                .rounded(px(theme::SEGMENT_RADIUS))
                .border_1()
                .border_color(rgb(pill_border))
                .bg(rgb(pill_bg))
                .text_color(rgb(palette.ink))
                .font_weight(FontWeight::MEDIUM)
                .shadow_sm()
                .child(label_str)
                .when_some(count, |tab, count| tab.child(count_badge(count)))
                .with_animation(
                    anim_id,
                    Animation::new(Duration::from_millis(SEGMENT_ANIMATION_MS))
                        .with_easing(ease_out_cubic),
                    move |tab, delta| {
                        tab.bg(lerp_rgb(palette.soft, pill_bg, delta))
                            .opacity(0.25 + 0.75 * delta)
                    },
                )
                .into_any_element()
        } else {
            div()
                .h_full()
                .px_3()
                .flex()
                .items_center()
                .gap_1p5()
                .rounded(px(theme::SEGMENT_RADIUS))
                .border_1()
                .border_color(rgb(pill_border))
                .bg(rgb(pill_bg))
                .text_color(rgb(palette.ink))
                .font_weight(FontWeight::MEDIUM)
                .shadow_sm()
                .child(label_str)
                .when_some(count, |tab, count| tab.child(count_badge(count)))
                .into_any_element()
        }
    } else {
        div()
            .h_full()
            .px_3()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(px(theme::SEGMENT_RADIUS))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_color(rgb(palette.muted))
            .hover(|tab| tab.text_color(rgb(palette.ink)))
            .child(label_str)
            .when_some(count, |tab, count| tab.child(count_badge(count)))
            .into_any_element()
    };

    keep_pointer_focus(div().id(elem_id))
        .h(px(theme::TAB_HEIGHT))
        .flex()
        .items_center()
        .rounded(px(theme::SEGMENT_RADIUS))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(theme::LABEL_SIZE))
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .active(|tab| tab.opacity(0.84))
        .child(body)
}

/// Grouped hairline-separated card shared across Settings and workspace pages.
pub(crate) fn card(rows: Vec<AnyElement>) -> Div {
    let palette = theme::palette();
    let system = theme::design_system();
    let shadows = theme::surface_shadows(palette);
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(theme::card_radius()))
        .when(system == DesignSystem::Brutalist, |c| c.border_2())
        .when(system != DesignSystem::Brutalist, |c| c.border_1())
        .border_color(theme::surface_border(palette))
        .bg(if system == DesignSystem::Glass {
            theme::glass_fill(palette.raised, if theme::is_dark() { 0xb4 } else { 0xd8 })
        } else {
            rgb(palette.raised).into()
        })
        .when(!shadows.is_empty(), |c| c.shadow(shadows))
        .overflow_hidden()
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
                        .rounded(px(match theme::design_system() {
                            DesignSystem::Brutalist => 0.,
                            DesignSystem::Skeuomorphic => 14.,
                            DesignSystem::Glass => 16.,
                            DesignSystem::Soft => 18.,
                            DesignSystem::Minimal => 14.,
                        }))
                        .when(theme::design_system() == DesignSystem::Brutalist, |b| b.border_2())
                        .when(theme::design_system() != DesignSystem::Brutalist, |b| b.border_1())
                        .border_color(theme::surface_border(palette))
                        .bg(if theme::design_system() == DesignSystem::Glass {
                            theme::glass_fill(
                                palette.raised,
                                if theme::is_dark() { 0xb0 } else { 0xd8 },
                            )
                        } else {
                            rgb(palette.raised).into()
                        })
                        .shadow(theme::surface_shadows(palette))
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

/// Smoothly fades a Mac window-control glyph on group hover when global
/// animations are enabled, or snaps immediately when animations are off.
#[cfg(not(target_os = "macos"))]
pub(crate) fn traffic_light_glyph(
    id: &'static str,
    icon: &'static str,
    ink: u32,
    hovered: bool,
) -> AnyElement {
    let glyph = theme::icon(icon).size(px(8.)).text_color(rgb(ink));
    let key = format!("traffic-glyph:{id}");
    if let Some(generation) = toggle_transition(&key, hovered) {
        let anim_id = ElementId::Name(format!("{key}:anim:{generation}").into());
        return div()
            .flex()
            .items_center()
            .justify_center()
            .child(glyph)
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(TRAFFIC_GLYPH_ANIMATION_MS))
                    .with_easing(ease_out_cubic),
                move |el, delta| {
                    let opacity = if hovered { delta } else { 1.0 - delta };
                    el.opacity(opacity)
                },
            )
            .into_any_element();
    }
    div()
        .flex()
        .items_center()
        .justify_center()
        .opacity(if hovered { 1.0 } else { 0.0 })
        .child(glyph)
        .into_any_element()
}

/// Smoothly fades and glides a newly revealed window-control group when global
/// animations are enabled, or renders immediately when animations are off.
#[cfg(not(target_os = "macos"))]
pub(crate) fn animated_window_controls(
    id: impl Into<ElementId>,
    child: impl IntoElement,
) -> AnyElement {
    let base = div().flex_none().flex().items_center().child(child);
    if !theme::animations_enabled() {
        return base.into_any_element();
    }
    base.with_animation(
        id,
        Animation::new(Duration::from_millis(REVEAL_ANIMATION_MS))
            .with_easing(ease_out_cubic),
        |el, delta| el.opacity(delta).ml(px(-4. * (1. - delta))),
    )
    .into_any_element()
}

/// Smoothly fades and glides a newly revealed dropdown menu or disclosure body.
pub(crate) fn animated_reveal(
    id: impl Into<ElementId>,
    child: impl IntoElement,
) -> AnyElement {
    let base = div().w_full().flex().flex_col().child(child);
    if !theme::animations_enabled() {
        return base.into_any_element();
    }
    base.with_animation(
        id,
        Animation::new(Duration::from_millis(REVEAL_ANIMATION_MS))
            .with_easing(ease_out_quint()),
        |el, delta| el.opacity(delta).mt(px(-8. * (1. - delta))),
    )
    .into_any_element()
}

/// Smoothly slides and fades the navigation sidebar open and closed,
/// unmounting its controls once the close animation completes so hidden
/// sidebar buttons never remain in keyboard tab order.
pub(crate) fn animated_sidebar<R: IntoElement>(
    open: bool,
    closing: bool,
    width: f32,
    rail: impl FnOnce() -> R,
) -> AnyElement {
    let generation = toggle_transition("sidebar-rail", open);
    if !open && !closing {
        return div()
            .w(px(0.))
            .flex_none()
            .h_full()
            .overflow_hidden()
            .into_any_element();
    }
    if let Some(generation) = generation {
        let anim_id = ElementId::Name(format!("sidebar-rail:anim:{generation}").into());
        div()
            .flex_none()
            .h_full()
            .overflow_hidden()
            .child(rail())
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(SIDEBAR_ANIMATION_MS))
                    .with_easing(ease_out_quint()),
                move |el, delta| {
                    let t = if open { delta } else { 1. - delta };
                    el.w(px(width * t)).opacity(t)
                },
            )
            .into_any_element()
    } else if open {
        div()
            .w(px(width))
            .flex_none()
            .h_full()
            .overflow_hidden()
            .child(rail())
            .into_any_element()
    } else {
        div()
            .w(px(0.))
            .flex_none()
            .h_full()
            .overflow_hidden()
            .into_any_element()
    }
}

/// Smoothly reveals a collapsible section body when toggled open while staying still on initial mount.
pub(crate) fn animated_section(
    id: impl Into<ElementId>,
    open: bool,
    body: impl IntoElement,
) -> AnyElement {
    let elem_id = id.into();
    let key = format!("section:{elem_id}");
    let generation = toggle_transition(&key, open);
    if !open {
        return div().into_any_element();
    }
    if let Some(generation) = generation {
        let anim_id = ElementId::Name(format!("{key}:anim:{generation}").into());
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(body)
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(REVEAL_ANIMATION_MS))
                    .with_easing(ease_out_quint()),
                |el, delta| el.opacity(delta).mt(px(-6. * (1. - delta))),
            )
            .into_any_element()
    } else {
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(body)
            .into_any_element()
    }
}

/// Chevron icon for expandable disclosures: smoothly rotates 90 degrees open and closed.
pub(crate) fn disclosure_chevron(
    id: impl Into<ElementId>,
    open: bool,
    color: u32,
) -> AnyElement {
    let elem_id = id.into();
    let key = format!("disclosure:{elem_id}");
    if let Some(generation) = toggle_transition(&key, open) {
        let anim_id = ElementId::Name(format!("{key}:anim:{generation}").into());
        theme::icon("chevron-right")
            .size(px(12.))
            .text_color(rgb(color))
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(DISCLOSURE_ANIMATION_MS))
                    .with_easing(ease_out_quint()),
                move |icon, delta| {
                    let angle = if open {
                        FRAC_PI_2 * delta
                    } else {
                        FRAC_PI_2 * (1. - delta)
                    };
                    icon.with_transformation(Transformation::rotate(radians(angle)))
                },
            )
            .into_any_element()
    } else if open {
        theme::icon("chevron-right")
            .size(px(12.))
            .text_color(rgb(color))
            .with_transformation(Transformation::rotate(radians(FRAC_PI_2)))
            .into_any_element()
    } else {
        theme::icon("chevron-right")
            .size(px(12.))
            .text_color(rgb(color))
            .into_any_element()
    }
}

/// Chevron icon for dropdown triggers: smoothly rotates 180 degrees open and closed.
pub(crate) fn dropdown_chevron(
    id: impl Into<ElementId>,
    open: bool,
    color: u32,
) -> AnyElement {
    let elem_id = id.into();
    let key = format!("dropdown:{elem_id}");
    if let Some(generation) = toggle_transition(&key, open) {
        let anim_id = ElementId::Name(format!("{key}:anim:{generation}").into());
        theme::icon("chevron")
            .size(px(12.))
            .text_color(rgb(color))
            .with_animation(
                anim_id,
                Animation::new(Duration::from_millis(DROPDOWN_ANIMATION_MS))
                    .with_easing(ease_out_quint()),
                move |icon, delta| {
                    let angle = if open { PI * delta } else { PI * (1. - delta) };
                    icon.with_transformation(Transformation::rotate(radians(angle)))
                },
            )
            .into_any_element()
    } else if open {
        theme::icon("chevron")
            .size(px(12.))
            .text_color(rgb(color))
            .with_transformation(Transformation::rotate(radians(PI)))
            .into_any_element()
    } else {
        theme::icon("chevron")
            .size(px(12.))
            .text_color(rgb(color))
            .into_any_element()
    }
}

/// Select/dropdown trigger button with clear resting border, surface fill,
/// hover elevation, and trailing animated chevron affordance.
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
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(rgb(if open {
            palette.accent
        } else {
            palette.rule
        }))
        .bg(rgb(if open {
            palette.selected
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
                keep_pointer_focus(button).cursor_pointer().hover(move |button| {
                    button
                        .bg(rgb(if open {
                            palette.selected
                        } else {
                            palette.control_hover
                        }))
                        .border_color(rgb(if open {
                            palette.accent
                        } else {
                            palette.control_border
                        }))
                })
            } else {
                button.opacity(0.55).cursor_default()
            }
        })
}

/// Elevated dropdown menu container with shadow and smooth reveal animation.
pub(crate) fn dropdown_menu(
    id: impl Into<ElementId>,
    items: Vec<AnyElement>,
) -> AnyElement {
    let palette = theme::palette();
    animated_reveal(
        id,
        theme::menu_shadow(div())
            .w_full()
            .p_1()
            .rounded(px(theme::CARD_RADIUS))
            .border_1()
            .border_color(rgb(palette.quiet_border))
            .bg(rgb(palette.raised))
            .flex()
            .flex_col()
            .gap_0p5()
            .children(items),
    )
}

/// Selectable option row inside `dropdown_menu` with hover highlight and active check.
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
        .rounded(px(theme::SEGMENT_RADIUS))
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

/// Interactive expandable disclosure row header with clear hover affordance,
/// optional trailing action hint, and an animated chevron badge.
#[allow(dead_code)]
pub(crate) fn disclosure_header(
    id: impl Into<ElementId>,
    chevron_id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    trailing_label: Option<SharedString>,
    open: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id.into()))
        .w_full()
        .min_h(px(52.))
        .px_4()
        .py_2()
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .bg(if open {
            rgb(palette.soft).into()
        } else {
            gpui::transparent_black()
        })
        .hover(move |row| row.bg(rgb(palette.control_hover)))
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
        .when_some(trailing_label, |row, hint| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if open { palette.accent } else { palette.muted }))
                    .child(hint),
            )
        })
        .child(
            div()
                .size(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme::CONTROL_RADIUS))
                .border_1()
                .border_color(rgb(if open {
                    palette.accent
                } else {
                    palette.rule
                }))
                .bg(rgb(if open {
                    palette.selected
                } else {
                    palette.soft
                }))
                .child(disclosure_chevron(
                    chevron_id,
                    open,
                    if open { palette.accent } else { palette.muted },
                )),
        )
}

/// Animated expandable disclosure body panel inside a Settings card.
pub(crate) fn disclosure_body(
    id: impl Into<ElementId>,
    content: impl IntoElement,
) -> AnyElement {
    let palette = theme::palette();
    animated_reveal(
        id,
        div()
            .w_full()
            .flex()
            .flex_col()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(rgb(palette.rule))
            .bg(rgb(palette.soft))
            .child(content),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_transition_skips_initial_mount_and_increments_on_flips() {
        let key = "test:switch-transition";
        assert_eq!(toggle_transition_with(key, false, true), None);
        assert_eq!(toggle_transition_with(key, false, true), None);
        assert_eq!(toggle_transition_with(key, true, true), Some(1));
        assert_eq!(toggle_transition_with(key, true, true), Some(1));
        assert_eq!(toggle_transition_with(key, false, true), Some(2));
    }

    #[test]
    fn toggle_transition_respects_global_animations_setting() {
        let key = "test:switch-animations-toggle";
        assert_eq!(toggle_transition_with(key, false, true), None);
        assert_eq!(toggle_transition_with(key, true, true), Some(1));

        assert_eq!(toggle_transition_with(key, false, false), None);
        assert_eq!(toggle_transition_with(key, true, false), None);

        // Re-enabling keeps the latest state without replaying a stale flip,
        // then animates again on the next user toggle.
        assert_eq!(toggle_transition_with(key, true, true), None);
        assert_eq!(toggle_transition_with(key, false, true), Some(1));
    }

    #[test]
    fn traffic_glyph_hover_transition_respects_global_animations() {
        let key = "test:traffic-glyph:traffic-close";
        // Initial mount stays still.
        assert_eq!(toggle_transition_with(key, false, true), None);
        // Hovering with animations enabled starts a transition.
        assert_eq!(toggle_transition_with(key, true, true), Some(1));
        assert_eq!(toggle_transition_with(key, false, true), Some(2));
        // Turning global animations off suppresses all glyph hover transitions.
        assert_eq!(toggle_transition_with(key, true, false), None);
        assert_eq!(toggle_transition_with(key, false, false), None);
    }

    #[test]
    fn ease_out_cubic_hits_endpoints_and_stays_visible_mid_flight() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        let mid = ease_out_cubic(0.25);
        assert!(mid > 0.5 && mid < 0.65, "expected visible mid-flight progress, got {mid}");
    }

    #[test]
    fn lerp_rgb_interpolates_endpoints_and_midpoint() {
        assert_eq!(lerp_rgb(0x000000, 0xffffff, 0.0), rgb(0x000000));
        assert_eq!(lerp_rgb(0x000000, 0xffffff, 1.0), rgb(0xffffff));
        assert_eq!(lerp_rgb(0x000000, 0xfe8040, 0.5), rgb(0x7f4020));
    }

    #[test]
    fn animation_pump_window_covers_all_one_shot_animations() {
        assert!(ANIMATION_PUMP_MS >= SWITCH_ANIMATION_MS);
        assert!(ANIMATION_PUMP_MS >= SEGMENT_ANIMATION_MS);
        assert!(ANIMATION_PUMP_MS >= SIDEBAR_ANIMATION_MS);
        assert!(ANIMATION_PUMP_MS >= REVEAL_ANIMATION_MS);
    }

    #[test]
    fn sliding_index_transition_animates_today_tab_switches_and_respects_reduced_motion() {
        let key = "test:today-tabs:switch";
        // Initial mount stays still.
        assert_eq!(index_transition_with(key, 0, true), None);
        // Switching Open (0) -> Waiting (1) -> Completed (2) records previous index and increments generation.
        assert_eq!(index_transition_with(key, 1, true), Some((0, 1)));
        // Re-rendering the same active index keeps the active generation.
        assert_eq!(index_transition_with(key, 1, true), Some((0, 1)));
        assert_eq!(index_transition_with(key, 2, true), Some((1, 2)));
        assert_eq!(index_transition_with(key, 0, true), Some((2, 3)));
        // Disabling animations globally suppresses sliding transitions and resets generation.
        assert_eq!(index_transition_with(key, 1, false), None);
        assert_eq!(index_transition_with(key, 1, true), None);
        assert_eq!(index_transition_with(key, 2, true), Some((1, 1)));
    }
}
