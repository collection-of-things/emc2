//! Window chrome, workspace toolbar, split layout math, account setup and modals.

use emc2_gpui_prototype::mail::MailAction;
use emc2_gpui_prototype::sidebar_layout::WindowControlsStyle;
#[cfg(windows)]
use gpui::WindowControlArea;
use gpui::{
    ClickEvent, Context, Div, FocusHandle, FontWeight, Pixels, Window, div,
    prelude::*, px, relative, rgb,
};

use crate::{
    Inbox, motion,
    settings::SettingsField,
    theme,
    ui::{ControlTooltip, control_base, focused_control, keep_pointer_focus},
};
#[cfg(not(target_os = "macos"))]
use crate::ui::traffic_light_glyph;

#[cfg(target_os = "linux")]
pub(crate) const LINUX_RESIZE_BORDER: f32 = 6.;

/// Returns whether Mac traffic-light buttons should sit inline right after the
/// Emc² brand lockup in the title bar instead of in an edge caption overlay.
pub(crate) fn mac_controls_inline_after_brand(style: WindowControlsStyle, right: bool) -> bool {
    style == WindowControlsStyle::MacOs && !right
}

/// Marks a title-bar region as draggable on Windows (via `WindowControlArea::Drag`)
/// and on Linux when client-side Mac window controls replace the native title bar.
pub(crate) fn titlebar_drag_area(el: Div, linux_csd: bool) -> Div {
    #[cfg(windows)]
    {
        let _ = linux_csd;
        el.occlude()
            .window_control_area(gpui::WindowControlArea::Drag)
    }
    #[cfg(target_os = "linux")]
    {
        if linux_csd {
            el.on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
        } else {
            el
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = linux_csd;
        el
    }
}

// Both sides grow together, so search stays centred on the window. Only the
// title side shrinks, after search reaches its minimum, so the trailing
// controls are never clipped.
pub(crate) fn header_side(basis: f32, shrink: f32) -> Div {
    let mut side = div()
        .flex_grow()
        .flex_basis(px(basis))
        .h_full()
        .flex()
        .items_center();
    side.style().flex_shrink = Some(shrink);
    side
}


pub(crate) fn icon_control(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
) -> gpui::Stateful<Div> {
    keep_pointer_focus(focused_control(id, "", focus))
        .p_0()
        .size(px(theme::ICON_CELL))
        .flex_none()
        .justify_center()
        .text_color(rgb(theme::palette().muted))
        .child(theme::icon(icon))
        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
}

pub(crate) fn toolbar_button(
    id: &'static str,
    label: &'static str,
    tooltip: &'static str,
    enabled: bool,
) -> gpui::Stateful<Div> {
    keep_pointer_focus(control_base(id, label))
        .focus(theme::focus_ring)
        .when(enabled, |button| {
            button.hover(|style| {
                style
                    .bg(rgb(theme::hover_fill(theme::palette().raised)))
                    .text_color(rgb(theme::palette().ink))
            })
            .active(|style| style.bg(rgb(theme::pressed_fill(theme::palette().raised))))
        })
        .when(!enabled, |button| button.cursor_default())
        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(tooltip)).into())
}

/// Renders subject and preview as one ellipsized text. GPUI 0.2.2 truncates
/// using the base font, so the heavier subject weight is the base and the
/// preview is the lighter highlight; the cut then always fits on one line.
/// Normal white-space keeps the flexible full-width layout cache keyed on its
/// final width; split rows supply a definite width before using no-wrap.

pub(crate) fn toolbar_icon(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    enabled: bool,
) -> gpui::Stateful<Div> {
    toolbar_icon_with_color(
        id,
        icon,
        label,
        focus,
        enabled,
        if enabled {
            theme::palette().nav_ink
        } else {
            theme::palette().control_disabled
        },
    )
}

pub(crate) fn toolbar_toggle(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    active: bool,
) -> gpui::Stateful<Div> {
    toolbar_icon_with_color(
        id,
        icon,
        label,
        focus,
        true,
        if active {
            theme::palette().accent
        } else {
            theme::palette().nav_ink
        },
    )
    .when(active, |button| {
        button.bg(rgb(theme::palette().accent_wash))
    })
}

pub(crate) fn toolbar_icon_with_color(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    enabled: bool,
    color: u32,
) -> gpui::Stateful<Div> {
    toolbar_button(id, "", label, enabled)
        .track_focus(focus)
        .p_0()
        .size(px(theme::ICON_CELL))
        .flex_none()
        .justify_center()
        .text_color(rgb(color))
        .child(theme::icon(icon).text_color(rgb(color)))
}


#[cfg(windows)]
pub(crate) fn caption_button(
    id: &'static str,
    icon: &'static str,
    area: WindowControlArea,
) -> gpui::Stateful<Div> {
    let close = matches!(area, WindowControlArea::Close);
    div()
        .id(id)
        .group(id)
        .occlude()
        .window_control_area(area)
        .w(px(theme::CAPTION_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .hover(move |button| {
            button.bg(rgb(if close {
                theme::CAPTION_CLOSE_HOVER
            } else {
                theme::palette().control_hover
            }))
        })
        .child(
            theme::icon(icon)
                .size(px(16.))
                .text_color(rgb(theme::palette().ink))
                .group_hover(id, move |icon| {
                    icon.text_color(rgb(if close {
                        0xffffff
                    } else {
                        theme::palette().ink
                    }))
                }),
        )
}


impl Inbox {
    /// Asks before moving mail to Trash. `t` is how far the dialog has
    /// arrived; while it leaves, clicks already reach the page behind it.
    pub(crate) fn trash_modal(&self, batch: bool, t: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let open = self.confirm_trash.is_some() || self.batch_trash();
        div().id("trash-overlay").absolute().inset_0().when(open, |overlay| overlay.occlude())
            .opacity(t)
            .bg(gpui::rgba(theme::BACKDROP)).flex().items_center().justify_center()
            .child(theme::floating_surface(div()).w(px(theme::TRASH_DIALOG_WIDTH)).max_w(relative(0.9))
                .relative().top(px(motion::travel(10., t)))
                .p_4().flex().flex_col().gap_3()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Move to Trash"))
                .child(div().text_color(rgb(theme::palette().muted)).child(
                    if batch {
                        "Move the selected emails to their provider’s Trash? This does not permanently delete them."
                    } else {
                        "Move this email to your provider’s Trash? It will be removed from this view. This does not permanently delete it."
                    }
                ))
                .child(div().flex().justify_between().gap_2()
                    .child(focused_control("cancel-trash", "Cancel", &self.mail_control_focus[5])
                        .on_click(cx.listener(|inbox, _, window, cx| inbox.dismiss_trash(window, cx))))
                    .child(focused_control("confirm-trash", "Move to Trash", &self.mail_control_focus[4])
                        .text_color(rgb(theme::palette().danger))
                        .on_click(cx.listener(|inbox, event: &ClickEvent, window, cx| {
                            if event.click_count() == 1 {
                                if inbox.batch_trash() {
                                    inbox.clear_batch_trash();
                                    inbox.act_checked(MailAction::Trash, cx);
                                    inbox.focus.focus(window);
                                    cx.notify();
                                    return;
                                }
                                inbox.act(MailAction::Trash, cx);
                                if inbox.confirm_trash.is_none() {
                                    inbox.focus.focus(window);
                                } else {
                                    inbox.dismiss_trash(window, cx);
                                }
                            }
                        }))))
                .when(!open, |dialog| dialog.child(motion::shield()))
            )
    }

    pub(crate) fn account_field(
        &self,
        i: usize,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let value = self
            .setup
            .as_ref()
            .and_then(|form| form.fields.get(i))
            .map_or("", String::as_str);
        let placeholder = match i {
            0 => "you@example.com",
            3 => "imap.example.com",
            5 => "smtp.example.com",
            _ => "",
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::palette().muted))
                    .child(label),
            )
            .child(self.settings_text_box(
                ("account-field", i),
                SettingsField::Account(i),
                value,
                placeholder,
                i == 1,
                false,
                cx,
            ))
    }

    pub(crate) fn has_detail_pane(&self) -> bool {
        self.open.is_some()
    }

    pub(crate) fn working_width(&self, window: &Window) -> Pixels {
        let sidebar = if self.sidebar.open {
            theme::SIDEBAR_WIDTH
        } else {
            0.
        };
        window.viewport_size().width
            - px(sidebar + 2. * (theme::frame_gap() + theme::viewport_edge_inset()))
    }

    pub(crate) fn max_list_width(&self, window: &Window) -> Pixels {
        (self.working_width(window) - px(theme::READER_MIN + theme::SPLITTER_WIDTH))
            .max(px(theme::LIST_MIN))
    }

    pub(crate) fn split_list_width(&self, window: &Window) -> Pixels {
        self.list_width
            .unwrap_or_else(|| {
                (window.viewport_size().width * 0.31)
                    .clamp(px(theme::LIST_MIN), px(theme::LIST_MAX))
            })
            .min(self.max_list_width(window))
    }

    /// A sidebar group heading that folds its rows; the fold is saved with the layout.

    pub(crate) fn linux_client_decorations(&self, window: &Window) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.sidebar.appearance.window_controls == WindowControlsStyle::MacOs
                && matches!(window.window_decorations(), gpui::Decorations::Client { .. })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = window;
            false
        }
    }

    pub(crate) fn inline_mac_window_controls(&self, window: &Window) -> bool {
        let wants_inline = mac_controls_inline_after_brand(
            self.sidebar.appearance.window_controls,
            self.sidebar.appearance.window_controls_right,
        );
        #[cfg(windows)]
        {
            let _ = window;
            wants_inline
        }
        #[cfg(target_os = "linux")]
        {
            self.linux_client_decorations(window) && wants_inline
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (window, wants_inline);
            false
        }
    }

    pub(crate) fn left_caption_overlay_active(&self) -> bool {
        cfg!(windows)
            && !self.sidebar.appearance.window_controls_right
            && self.sidebar.appearance.window_controls == WindowControlsStyle::Windows
    }

    pub(crate) fn right_caption_overlay_active(&self, window: &Window) -> bool {
        #[cfg(windows)]
        {
            let _ = window;
            self.sidebar.appearance.window_controls_right
        }
        #[cfg(target_os = "linux")]
        {
            self.linux_client_decorations(window) && self.sidebar.appearance.window_controls_right
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = window;
            false
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn caption_reserved_width(&self) -> f32 {
        match self.sidebar.appearance.window_controls {
            WindowControlsStyle::Windows => theme::CAPTION_WIDTH * 3. + 8.,
            WindowControlsStyle::MacOs => theme::TRAFFIC_CONTROLS_WIDTH + 8.,
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn caption_reserved_width(&self) -> f32 {
        0.0
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn mac_window_controls(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hovered = self.mac_controls_hovered;
        let group = div()
            .id("mac-window-controls")
            // Without this the root's focus listener prevents the default on
            // mouse down, and Windows then drops the press on the buttons.
            // The group, not each button, blocks it so hovering any button
            // still reveals all three glyphs.
            .occlude()
            .flex_none()
            .flex()
            .items_center()
            // A definite width: when the group measures short, the drag strip
            // beside it slides over the buttons and swallows their clicks.
            .w(px(3. * theme::TRAFFIC_LIGHT_HIT))
            .on_hover(cx.listener(|inbox, is_hovered: &bool, _, cx| {
                if inbox.mac_controls_hovered != *is_hovered {
                    inbox.mac_controls_hovered = *is_hovered;
                    cx.notify();
                }
            }))
            .child(traffic_light_button(
                "traffic-close",
                "traffic-close",
                "Close",
                theme::TRAFFIC_CLOSE,
                theme::TRAFFIC_CLOSE_INK,
                hovered,
                TrafficAction::Close,
                cx,
            ))
            .child(traffic_light_button(
                "traffic-min",
                "traffic-min",
                "Minimize",
                theme::TRAFFIC_MIN,
                theme::TRAFFIC_MIN_INK,
                hovered,
                TrafficAction::Minimize,
                cx,
            ))
            .child(traffic_light_button(
                "traffic-max",
                "traffic-max",
                "Maximize",
                theme::TRAFFIC_MAX,
                theme::TRAFFIC_MAX_INK,
                hovered,
                TrafficAction::Maximize,
                cx,
            ));
        group.into_any_element()
    }

    pub(crate) fn workspace_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let controls_width = self.caption_reserved_width();
        let left_caption_inset = self.left_caption_overlay_active() && !self.sidebar.open;
        let right_caption_inset = self.right_caption_overlay_active(window);
        let inline_mac = !self.sidebar.open && self.inline_mac_window_controls(window);
        let linux_csd = self.linux_client_decorations(window);
        div()
            .h(px(theme::HEADER_HEIGHT))
            .flex_none()
            .pt(px(theme::HEADER_TOP_INSET))
            .when(left_caption_inset, |bar| bar.pl(px(controls_width)))
            .when(!left_caption_inset && self.sidebar.open, |bar| bar.pl_2p5())
            .when(!left_caption_inset && !self.sidebar.open, |bar| bar.pl_4())
            .when(!right_caption_inset || self.preview, |bar| bar.pr_4())
            .when(right_caption_inset && !self.preview, |bar| {
                bar.pr(px(controls_width))
            })
            .flex()
            .items_center()
            .gap_2()
            .when(self.preview && !self.sidebar.open, |bar| {
                bar.child(
                    icon_control(
                        "sidebar-toggle",
                        "sidebar",
                        "Show sidebar ([)",
                        &self.rail_focus[1],
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_sidebar(cx))),
                )
            })
            .when(inline_mac, |bar| {
                #[cfg(not(target_os = "macos"))]
                {
                    bar.child(self.mac_window_controls(cx))
                }
                #[cfg(target_os = "macos")]
                {
                    bar
                }
            })
            .when(self.preview, |bar| {
                let (title, search, trailing) = self.header_controls(cx);
                bar.child(
                    titlebar_drag_area(
                        header_side(theme::HEADER_TITLE_SIDE_WIDTH, 1.)
                            .min_w(px(theme::HEADER_TITLE_WIDTH))
                            .h_full()
                            .flex()
                            .items_center(),
                        linux_csd,
                    )
                    .child(title),
                )
                .child(search)
                .child(
                    header_side(theme::HEADER_SIDE_WIDTH, 0.)
                        .gap_2()
                        .children(trailing)
                        .children(self.toolbar_settings(cx))
                        .when(right_caption_inset, |side| {
                            side.child(div().flex_none().w(px(controls_width - 16.)))
                        }),
                )
            })
            .when(!self.preview, |bar| {
                bar.child(
                    titlebar_drag_area(
                        div().flex_1().h_full().flex().items_center(),
                        linux_csd,
                    )
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.page_title()),
                )
            })
            .when(!self.preview, |bar| bar.children(self.toolbar_settings(cx)))
    }

    pub(crate) fn toolbar_settings(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut items = Vec::new();
        if self.preference_error {
            items.push(
                div()
                    .font_family(theme::META_FONT)
                    .text_size(px(theme::META_SIZE))
                    .text_color(rgb(theme::palette().muted))
                    .child("Image preference could not be saved.")
                    .into_any_element(),
            );
        }
        items.push(
            theme::toolbar_group()
                .child(
                    icon_control(
                        "appearance-toggle",
                        if theme::is_dark() { "sun" } else { "moon" },
                        if theme::is_dark() {
                            "Switch to light mode"
                        } else {
                            "Switch to dark mode"
                        },
                        &self.appearance_focus,
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| {
                        inbox.toggle_appearance_mode(cx);
                    })),
                )
                .children(
                    [
                        ("privacy-toggle", "eye", self.settings.privacy),
                        ("image-toggle", "image", self.settings.images()),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(index, (id, icon, enabled))| {
                        let label = match (index, enabled) {
                            (0, true) => "Privacy: on",
                            (0, false) => "Privacy: off",
                            (_, true) => "Images: on",
                            (_, false) => "Images: off",
                        };
                        toolbar_toggle(
                            id,
                            icon,
                            label,
                            &self.reader_toggles[index],
                            if index == 0 { enabled } else { !enabled },
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.update_reader_settings(index == 0, cx);
                        }))
                    }),
                )
                .into_any_element(),
        );
        items
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn linux_resize_handles(&self, window: &Window) -> Vec<gpui::AnyElement> {
        if !self.linux_client_decorations(window) || window.is_maximized() {
            return Vec::new();
        }
        let edge = LINUX_RESIZE_BORDER;
        let corner = LINUX_RESIZE_BORDER * 2.;
        let handle = |id: &'static str,
                      resize: gpui::ResizeEdge,
                      cursor: gpui::CursorStyle,
                      el: Div| {
            el.id(id)
                .absolute()
                .cursor(cursor)
                .on_mouse_down(gpui::MouseButton::Left, move |_, window, _| {
                    window.start_window_resize(resize);
                })
                .into_any_element()
        };
        vec![
            handle(
                "linux-resize-top",
                gpui::ResizeEdge::Top,
                gpui::CursorStyle::ResizeUpDown,
                div().top_0().left(px(corner)).right(px(corner)).h(px(edge)),
            ),
            handle(
                "linux-resize-bottom",
                gpui::ResizeEdge::Bottom,
                gpui::CursorStyle::ResizeUpDown,
                div()
                    .bottom_0()
                    .left(px(corner))
                    .right(px(corner))
                    .h(px(edge)),
            ),
            handle(
                "linux-resize-left",
                gpui::ResizeEdge::Left,
                gpui::CursorStyle::ResizeLeftRight,
                div().left_0().top(px(corner)).bottom(px(corner)).w(px(edge)),
            ),
            handle(
                "linux-resize-right",
                gpui::ResizeEdge::Right,
                gpui::CursorStyle::ResizeLeftRight,
                div()
                    .right_0()
                    .top(px(corner))
                    .bottom(px(corner))
                    .w(px(edge)),
            ),
            handle(
                "linux-resize-top-left",
                gpui::ResizeEdge::TopLeft,
                gpui::CursorStyle::ResizeUpLeftDownRight,
                div().top_0().left_0().size(px(corner)),
            ),
            handle(
                "linux-resize-top-right",
                gpui::ResizeEdge::TopRight,
                gpui::CursorStyle::ResizeUpRightDownLeft,
                div().top_0().right_0().size(px(corner)),
            ),
            handle(
                "linux-resize-bottom-left",
                gpui::ResizeEdge::BottomLeft,
                gpui::CursorStyle::ResizeUpRightDownLeft,
                div().bottom_0().left_0().size(px(corner)),
            ),
            handle(
                "linux-resize-bottom-right",
                gpui::ResizeEdge::BottomRight,
                gpui::CursorStyle::ResizeUpLeftDownRight,
                div().bottom_0().right_0().size(px(corner)),
            ),
        ]
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn window_caption(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let right = self.sidebar.appearance.window_controls_right;
        if !(self.left_caption_overlay_active() || self.right_caption_overlay_active(window)) {
            return None;
        }
        let base = div()
            .absolute()
            .top_0()
            .when(right, |bar| bar.right_0())
            .when(!right, |bar| bar.left_0())
            .h(px(theme::HEADER_HEIGHT + theme::HEADER_TOP_INSET))
            .flex();
        match self.sidebar.appearance.window_controls {
            WindowControlsStyle::Windows => {
                #[cfg(windows)]
                {
                    Some(
                        base.child(caption_button(
                            "caption-min",
                            "caption-minimize",
                            WindowControlArea::Min,
                        ))
                        .child(caption_button(
                            "caption-max",
                            if window.is_maximized() {
                                "caption-restore"
                            } else {
                                "caption-maximize"
                            },
                            WindowControlArea::Max,
                        ))
                        .child(caption_button(
                            "caption-close",
                            "close",
                            WindowControlArea::Close,
                        )),
                    )
                }
                #[cfg(not(windows))]
                {
                    let _ = (window, base);
                    None
                }
            }
            WindowControlsStyle::MacOs => {
                let _ = window;
                Some(
                    base.px_2()
                        .items_center()
                        .child(self.mac_window_controls(cx)),
                )
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
#[derive(Clone, Copy)]
enum TrafficAction {
    Close,
    Minimize,
    Maximize,
}

#[cfg(not(target_os = "macos"))]
fn traffic_light_button(
    id: &'static str,
    icon: &'static str,
    tooltip: &'static str,
    color: u32,
    ink: u32,
    hovered: bool,
    action: TrafficAction,
    cx: &mut Context<Inbox>,
) -> gpui::Stateful<Div> {
    let button = div()
        .id(id)
        .group(id)
        .w(px(theme::TRAFFIC_LIGHT_HIT))
        .h(px(theme::CONTROL_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(tooltip)).into())
        .child(
            div()
                .id("dot")
                .size(px(theme::TRAFFIC_LIGHT_SIZE))
                .rounded_full()
                .bg(rgb(color))
                .flex()
                .items_center()
                .justify_center()
                .group_active(id, move |dot| dot.bg(rgb(theme::mix(0x000000, color, 0.22))))
                .child(traffic_light_glyph(id, icon, ink, hovered)),
        );
    #[cfg(windows)]
    {
        let _ = cx;
        let area = match action {
            TrafficAction::Close => WindowControlArea::Close,
            TrafficAction::Minimize => WindowControlArea::Min,
            TrafficAction::Maximize => WindowControlArea::Max,
        };
        button.window_control_area(area)
    }
    #[cfg(not(windows))]
    {
        match action {
            TrafficAction::Close => button.on_click(cx.listener(|inbox, _, window, cx| {
                let needs_confirmation = inbox.needs_window_close_confirmation(window, cx);
                crate::window_close::request_close(window, cx, needs_confirmation);
            })),
            TrafficAction::Minimize => button.on_click(|_, window, _| window.minimize_window()),
            TrafficAction::Maximize => button.on_click(|_, window, _| window.zoom_window()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_controls_sit_inline_after_brand_unless_pinned_right() {
        assert!(mac_controls_inline_after_brand(
            WindowControlsStyle::MacOs,
            false
        ));
        assert!(!mac_controls_inline_after_brand(
            WindowControlsStyle::MacOs,
            true
        ));
        assert!(!mac_controls_inline_after_brand(
            WindowControlsStyle::Windows,
            false
        ));
        assert!(!mac_controls_inline_after_brand(
            WindowControlsStyle::Windows,
            true
        ));
    }
}
