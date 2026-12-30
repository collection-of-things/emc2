//! Navigation sidebar (Workspace, Mail, and Accounts sections).

use emc2_gpui_prototype::{
    mail::{Destination, MailView, ResolvedPin},
    sidebar_layout::{DesignSystem, Heading, PinKind, SidebarPin, pin_edit_directions, pin_title},
    workspace::WorkPage,
};
use gpui::{Context, Div, FontWeight, div, prelude::*, px, rgb, rgba};

use crate::{
    Inbox, now_millis, sender_visual,
    shell::icon_control,
    theme,
    ui::{control_base, count_badge, icon_button, keep_pointer_focus, text_button},
};

const NAV_ICON_SIZE: f32 = 15.;
const NAV_ICON_SLOT: f32 = 16.;

fn nav_icon_slot(icon: &'static str, color: u32) -> Div {
    div()
        .size(px(NAV_ICON_SLOT))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            theme::icon(icon)
                .size(px(NAV_ICON_SIZE))
                .text_color(rgb(color)),
        )
}

pub(crate) fn rail_control(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    rail_row_styled(id, icon, label, palette.nav_ink, palette.nav_ink)
        .hover(move |row| row.bg(rgba(palette.nav_selected)))
}

fn rail_item(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    active: bool,
) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    let system = theme::design_system();
    rail_row_styled(id, icon, label, palette.nav_ink, palette.nav_ink)
        .rounded(px(theme::control_radius()))
        .when(active, |row| {
            row.bg(rgba(palette.nav_selected))
                .font_weight(FontWeight::MEDIUM)
                // A shadow would show through the translucent fill, so only
                // the bold system marks the row beyond its color.
                .when(system == DesignSystem::Brutalist, theme::outline)
        })
        .hover(move |row| row.bg(rgba(palette.nav_selected)))
}

fn rail_row_styled(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    icon_color: u32,
    text_color: u32,
) -> gpui::Stateful<Div> {
    control_base(id, "")
        .w_full()
        .h(px(theme::nav_height()))
        .text_color(rgb(text_color))
        .gap_2p5()
        .child(nav_icon_slot(icon, icon_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_height(px(NAV_ICON_SLOT))
                .line_clamp(1)
                .overflow_hidden()
                .text_ellipsis()
                .child(label),
        )
}

/// Keyboard activation needs a visible focus target if its control disappears;
/// pointer focus never enters the control.
pub(crate) fn pin_keyboard_activation(event: &gpui::ClickEvent) -> bool {
    matches!(event, gpui::ClickEvent::Keyboard(_))
}

impl Inbox {
    fn rail_section(
        &self,
        heading: Heading,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let folded = self.sidebar.folded(heading);
        let palette = theme::palette();
        keep_pointer_focus(div().id(label))
            .w_full()
            .h(px(theme::NAV_HEADING_HEIGHT))
            .px_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .rounded(px(theme::control_radius()))
            .text_size(px(theme::META_SIZE))
            .line_height(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(palette.muted))
            .cursor_pointer()
            .hover(move |row| {
                row.bg(rgba(palette.nav_selected))
                    .text_color(rgb(palette.nav_ink))
            })
            .tab_index(0)
            .border_1()
            .border_color(gpui::transparent_black())
            .focus(theme::focus_ring)
            .child(label)
            .child(crate::ui::disclosure_chevron(
                ("rail-section-chevron", heading as usize),
                !folded,
                palette.muted,
            ))
            .on_click(cx.listener(move |inbox, _, _, cx| inbox.toggle_fold(heading, cx)))
    }

    /// A mail view row; its count shows only when non-zero or while the view is open.
    fn mail_view_row(
        &self,
        view: MailView,
        icon: &'static str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let active = self.mail_page() && self.view == view && !self.controls.current_destination_is_pin();
        rail_item(view.label(), icon, view.label(), active)
            .tab_index(0)
            .border_1()
            .focus(theme::focus_ring)
            .when(count > 0 || active && view.counted(), |row| {
                row.child(count_badge(count))
            })
            .on_click(cx.listener(move |inbox, event, window, cx| {
                inbox.activate_mail_view(view, event, window, cx);
            }))
    }


    fn toggle_pin_editing(&mut self, cx: &mut Context<Self>) {
        self.pin_editing = !self.pin_editing;
        cx.notify();
    }

    fn unpin_sidebar_pin(&mut self, pin: SidebarPin, cx: &mut Context<Self>) {
        self.sidebar.inbox.set_pin(pin, false);
        if self.resolved_sidebar_pins().is_empty() {
            self.pin_editing = false;
        }
        self.save_sidebar();
        cx.notify();
    }

    fn move_sidebar_pin(&mut self, pin: SidebarPin, direction: isize, cx: &mut Context<Self>) {
        let visible: Vec<SidebarPin> = self
            .resolved_sidebar_pins()
            .into_iter()
            .map(|resolved| resolved.pin)
            .collect();
        if self.sidebar.inbox.move_visible_pin(&pin, &visible, direction) {
            self.save_sidebar();
            cx.notify();
        }
    }

    fn pinned_view_row(
        &self,
        resolved: ResolvedPin,
        index: usize,
        pin_count: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let pin = resolved.pin.clone();
        let open_pin = pin.clone();
        let kind = match &pin {
            SidebarPin::Saved(_) => PinKind::SavedView,
            SidebarPin::AutoLabel(_) => PinKind::AutoLabel,
        };
        let label = pin_title(
            kind,
            resolved.source_index,
            &resolved.name,
            self.settings.privacy,
        );
        let active = self.mail_page()
            && matches!(self.controls.current_destination(), Destination::Pin(current, _) if current == &pin);
        let palette = theme::palette();
        let stable = pin.stable_id();
        let (can_move_up, can_move_down) = pin_edit_directions(index, pin_count);
        div()
            .id(gpui::SharedString::from(format!("pin-row-{stable}")))
            .w_full()
            .min_h(px(theme::nav_height()))
            .flex()
            .items_center()
            .gap_1()
            .child(
                keep_pointer_focus(
                    div().id(gpui::SharedString::from(format!("pin-open-{stable}"))),
                )
                .flex_1()
                .min_w_0()
                .h(px(theme::nav_height()))
                .px_2()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded(px(theme::control_radius()))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(theme::LABEL_SIZE))
                .text_color(rgb(palette.nav_ink))
                .cursor_pointer()
                .hover(move |row| row.bg(rgba(palette.nav_selected)))
                .when(active, |row| {
                    row.bg(rgba(palette.nav_selected))
                        .font_weight(FontWeight::MEDIUM)
                })
                .tab_index(0)
                .focus(theme::focus_ring)
                .child(nav_icon_slot(
                    match kind {
                        PinKind::SavedView => "filter",
                        PinKind::AutoLabel => "star",
                    },
                    palette.nav_ink,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(NAV_ICON_SLOT))
                        .line_clamp(1)
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(label),
                )
                .on_click(cx.listener(move |inbox, _, window, cx| {
                    inbox.open_pin(open_pin.clone(), cx);
                    if inbox.composer.is_none() && inbox.setup.is_none() {
                        inbox.focus.focus(window);
                    }
                })),
            )
            .when(self.pin_editing, |row| {
                let mut controls = div().flex().flex_none().items_center();
                if can_move_up {
                    let pin = pin.clone();
                    controls = controls.child(
                        icon_button(
                            gpui::SharedString::from(format!("pin-up-{stable}")),
                            "prev",
                            "Move pinned view up",
                        )
                        .on_click(cx.listener(move |inbox, event, window, cx| {
                            inbox.move_sidebar_pin(pin.clone(), -1, cx);
                            if pin_keyboard_activation(event) && index == 1 {
                                inbox.pin_edit_focus.focus(window);
                            }
                        })),
                    );
                }
                if can_move_down {
                    let pin = pin.clone();
                    controls = controls.child(
                        icon_button(
                            gpui::SharedString::from(format!("pin-down-{stable}")),
                            "next",
                            "Move pinned view down",
                        )
                        .on_click(cx.listener(move |inbox, event, window, cx| {
                            inbox.move_sidebar_pin(pin.clone(), 1, cx);
                            if pin_keyboard_activation(event) && index + 2 == pin_count {
                                inbox.pin_edit_focus.focus(window);
                            }
                        })),
                    );
                }
                row.child(controls.child(
                    icon_button(
                        gpui::SharedString::from(format!("pin-remove-{stable}")),
                        "close",
                        "Unpin view",
                    )
                    .on_click(cx.listener(move |inbox, event, window, cx| {
                        let keyboard = pin_keyboard_activation(event);
                        inbox.unpin_sidebar_pin(pin.clone(), cx);
                        if keyboard {
                            if inbox.pin_editing {
                                inbox.pin_edit_focus.focus(window);
                            } else {
                                inbox.rail_focus[1].focus(window);
                            }
                        }
                    })),
                ))
            })
            .into_any_element()
    }

    pub(crate) fn source_rail(&self, window: &gpui::Window, cx: &mut Context<Self>) -> Div {
        let ready = self.preview && self.snapshot.is_some();
        let running =
            self.sync_pending || self.snapshot.as_ref().is_some_and(|state| state.syncing);
        let accounts = self.rail_accounts();
        let counts = self.view_counts;
        let inbox_count = (counts.inbox > 0).then_some(counts.inbox);
        let draft_count = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.draft_count)
            .filter(|&count| count > 0);
        let count = |view: MailView| match view {
            MailView::Attention => counts.attention,
            MailView::Snoozed => counts.snoozed,
            MailView::Handled => counts.handled,
            _ => 0,
        };
        let waiting_due = counts.waiting_due;
        let pins = if ready {
            self.resolved_sidebar_pins()
        } else {
            Vec::new()
        };
        let pin_count = pins.len();
        // Settings and workspace pages replace the mail views, so none of them reads as current.
        let current = self.mail_page();
        let mut nav = div()
            .id("source-rail-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .pt_2()
            .pb_4();
        if ready {
            let palette = theme::palette();
            let has_account = self
                .snapshot
                .as_ref()
                .is_some_and(|state| !state.accounts.is_empty());
            let compose_enabled = self.setup.is_none();
            let compose_shortcut = current && compose_enabled && has_account;
            let compose_ink = if compose_enabled {
                palette.ink
            } else {
                palette.control_disabled
            };
            nav = nav.child(
                control_base("compose", "")
                    .w_full()
                    .h(px(32.))
                    .px_2p5()
                    .gap_2()
                    .rounded(px(theme::control_radius()))
                    .font_weight(FontWeight::MEDIUM)
                    .map(theme::button_frame)
                    .when(theme::design_system() == DesignSystem::Minimal, |button| {
                        button.border_color(rgb(palette.rule))
                    })
                    .child(
                        theme::icon("compose")
                            .size(px(15.))
                            .text_color(rgb(compose_ink)),
                    )
                    .child(div().flex_1().child("New message"))
                    .when(compose_enabled, |button| {
                        button
                            .tab_index(0)
                            .bg(rgb(palette.raised))
                            .text_color(rgb(palette.ink))
                            .hover(|button| button.bg(rgb(palette.control_hover)))
                            .focus(theme::focus_ring)
                            .on_click(
                                cx.listener(|inbox, _, window, cx| inbox.show_composer(window, cx)),
                            )
                    })
                    .when(!compose_enabled, |button| {
                        button
                            .cursor_default()
                            .bg(rgb(palette.soft))
                            .text_color(rgb(palette.control_disabled))
                    })
                    .when(compose_shortcut, |button| {
                        button.child(
                            div()
                                .flex_none()
                                .h(px(18.))
                                .min_w(px(18.))
                                .px_1()
                                .rounded(px(theme::segment_radius()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgb(palette.soft))
                                .font_family(theme::META_FONT)
                                .text_size(px(theme::META_SIZE))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(palette.muted))
                                .child("C"),
                        )
                    }),
            );
        }
        nav = nav.child(
            div()
                .mt_2p5()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(self.rail_section(Heading::Workspace, "Workspace", cx))
                .child(crate::ui::animated_section(
                    "rail-section-workspace",
                    !self.sidebar.folded(Heading::Workspace),
                    || div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .children(WorkPage::ALL.into_iter().map(|page| {
                            rail_item(
                                page.icon(),
                                page.icon(),
                                page.label(),
                                self.work_page == Some(page),
                            )
                            .when(ready, |row| {
                                row.tab_index(0)
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .focus(theme::focus_ring)
                                    .on_click(cx.listener(move |inbox, _, window, cx| {
                                        inbox.open_work_page(page, window, cx)
                                    }))
                            })
                            .when(!ready, |row| row.cursor_default())
                        })),
                )),
        );
        nav = nav.child(
            div()
                .mt_2p5()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(self.rail_section(Heading::Mail, "Mail", cx))
                .child(crate::ui::animated_section(
                    "rail-section-mail",
                    !self.sidebar.folded(Heading::Mail),
                    || div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .when(ready, |mail| {
                        mail.child(self.mail_view_row(
                            MailView::Attention,
                            "star",
                            count(MailView::Attention),
                            cx,
                        ))
                    })
                    .child(
                        rail_item(
                            "inbox-view",
                            "inbox",
                            "Inbox",
                            current && self.view.inbox_tab().is_some() && !self.controls.current_destination_is_pin(),
                        )
                            .when_some(inbox_count, |row, count| row.child(count_badge(count)))
                            .when(self.preview, |row| {
                                row.tab_index(0)
                                    .border_1()
                                    .focus(theme::focus_ring)
                                    .on_click(cx.listener(|inbox, _, window, cx| {
                                        inbox.cancel_pending_startup();
                                        if inbox.view.inbox_tab().is_none()
                                            || inbox.controls.current_destination_is_pin()
                                        {
                                            inbox.switch_view(MailView::Primary, cx);
                                        } else if !inbox.mail_page() {
                                            inbox.close_theme_dialog(cx);
                                            inbox.settings_page = None;
                                            inbox.work_page = None;
                                            inbox.drafts_page = false;
                                            inbox.show_pending_unavailable_notice(cx);
                                            cx.notify();
                                        }
                                        if inbox.composer.is_none() && inbox.setup.is_none() {
                                            inbox.focus.focus(window);
                                        }
                                    }))
                            }),
                    )
                    .when(ready, |mail| {
                        let snoozed = count(MailView::Snoozed);
                        mail.child(
                            rail_item("drafts-outbox", "drafts", "Drafts", self.drafts_visible())
                                .when_some(draft_count, |row, count| row.child(count_badge(count)))
                                .tab_index(0)
                                .border_1()
                                .focus(theme::focus_ring)
                                .on_click(cx.listener(|inbox, _, window, cx| {
                                    inbox.show_drafts(window, cx)
                                })),
                        )
                        .when(
                            snoozed > 0 || current && self.view == MailView::Snoozed,
                            |mail| {
                                mail.child(self.mail_view_row(
                                    MailView::Snoozed,
                                    "snooze",
                                    snoozed,
                                    cx,
                                ))
                            },
                        )
                        .child(self.mail_view_row(
                            MailView::Handled,
                            "done",
                            count(MailView::Handled),
                            cx,
                        ))
                        .child(self.mail_view_row(MailView::Done, "archive", 0, cx))
                        .child(self.mail_view_row(MailView::Sent, "sent", 0, cx))
                        .child(self.mail_view_row(MailView::Waiting, "reply", waiting_due, cx))
                        .child(self.mail_view_row(
                            MailView::Cached,
                            "cached",
                            0,
                            cx,
                        ))
                        .children(
                            pins.into_iter()
                                .enumerate()
                                .map(|(index, resolved)| {
                                    self.pinned_view_row(resolved, index, pin_count, cx)
                                })
                                .collect::<Vec<_>>(),
                        )
                        .when(pin_count > 0, |mail| {
                            mail.child(div().pt_1().child(
                                text_button(
                                    "edit-pinned-views",
                                    if self.pin_editing { "Done" } else { "Edit pinned views" },
                                )
                                .track_focus(&self.pin_edit_focus)
                                .on_click(cx.listener(|inbox, _, _, cx| {
                                    inbox.toggle_pin_editing(cx)
                                })),
                            ))
                        })
                    }),
                )),
        );
        // Keep Accounts inside the main nav flow (Workspace -> Mail -> Accounts)
        // matching the Electron sidebar so it sits naturally below Mail.
        let all_active = self.account_filter.is_none();
        let accounts_palette = theme::palette();
        nav = nav.child(
            div()
                .mt_2p5()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(self.rail_section(Heading::Accounts, "Accounts", cx))
                .child(crate::ui::animated_section(
                    "rail-section-accounts",
                    !self.sidebar.folded(Heading::Accounts),
                    || div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .when(!accounts.is_empty(), |group| {
                            let palette = accounts_palette;
                            let icon_color = palette.nav_ink;
                            group.child(
                                rail_row_styled(
                                    "account-all",
                                    "accounts",
                                    "All accounts",
                                    icon_color,
                                    palette.nav_ink,
                                )
                                    .relative()
                                    .hover(move |row| row.bg(rgba(palette.nav_selected)))
                                    .when(all_active, |row| {
                                        row.bg(rgba(palette.nav_selected))
                                            .font_weight(FontWeight::MEDIUM)
                                    })
                                    .when(self.preview, |row| {
                                        row.tab_index(0)
                                            .border_1()
                                            .border_color(gpui::transparent_black())
                                            .focus(theme::focus_ring)
                                            .on_click(cx.listener(|inbox, event, window, cx| {
                                                inbox.activate_account_filter(
                                                    None, event, window, cx,
                                                );
                                            }))
                                    }),
                            )
                        })
                        .children(accounts.iter().enumerate().map(|(index, account)| {
                            let palette = accounts_palette;
                            let label = self.account_label(index, account);
                            let id = account.id.clone();
                            let active = self.account_filter.as_ref() == Some(&account.id);
                            div()
                                .id(("account-filter", index))
                                .relative()
                                .w_full()
                                .min_h(px(theme::nav_height()))
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .rounded(px(theme::control_radius()))
                                .border_1()
                                .border_color(gpui::transparent_black())
                                .text_size(px(theme::LABEL_SIZE))
                                .text_color(rgb(palette.nav_ink))
                                .when(active, |row| {
                                    row.bg(rgba(palette.nav_selected))
                                        .font_weight(FontWeight::MEDIUM)
                                })
                                .when(self.preview, |row| {
                                    row.cursor_pointer()
                                        .hover(move |row| row.bg(rgba(palette.nav_selected)))
                                        .tab_index(0)
                                        .focus(theme::focus_ring)
                                        .on_click(cx.listener(move |inbox, event, window, cx| {
                                            inbox.activate_account_filter(
                                                Some(id.clone()),
                                                event,
                                                window,
                                                cx,
                                            );
                                        }))
                                })
                                .child(sender_visual::provider(
                                    account,
                                    self.settings.privacy,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .line_height(px(NAV_ICON_SLOT))
                                                .line_clamp(1)
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .child(label),
                                        )
                                        .when_some(
                                            account.sync_status.as_deref().or(account
                                                .error
                                                .as_ref()
                                                .map(|_| "Sync failed")),
                                            |row, status| {
                                                row.child(
                                                    div()
                                                        .font_family(theme::META_FONT)
                                                        .text_size(px(theme::META_SIZE))
                                                        .text_color(rgb(theme::palette().muted))
                                                        .child(status.to_owned()),
                                                )
                                            },
                                        ),
                                )
                        }))
                        .when(ready, |group| {
                            let palette = accounts_palette;
                            group.child(
                                keep_pointer_focus(div().id("account-add"))
                                    .w_full()
                                    .h(px(theme::nav_height()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(theme::control_radius()))
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .cursor_pointer()
                                    .hover(move |row| row.bg(rgba(palette.nav_selected)))
                                    .track_focus(&self.account_buttons[0])
                                    .tab_index(0)
                                    .focus(theme::focus_ring)
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| crate::ControlTooltip("Add account")).into()
                                    })
                                    .on_click(cx.listener(|inbox, _, window, cx| {
                                        inbox.show_account_form(window, cx)
                                    }))
                                    .child(
                                        theme::icon("add")
                                            .size(px(NAV_ICON_SIZE))
                                            .text_color(rgb(palette.nav_ink)),
                                    ),
                            )
                        }),
                )),
        );
        div()
            .w(px(theme::SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(theme::HEADER_HEIGHT))
                    .flex_none()
                    .pt(px(theme::HEADER_TOP_INSET))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .when(self.left_caption_overlay_active(), |brand| {
                        brand.pl(px(self.caption_reserved_width()))
                    })
                    .when(self.preview && self.sidebar.open, |header| {
                        header.child(
                            icon_control(
                                "sidebar-toggle",
                                "sidebar",
                                "Hide sidebar ([)",
                                &self.rail_focus[1],
                            )
                            .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_sidebar(cx))),
                        )
                    })
                    .child(
                        crate::shell::titlebar_drag_area(
                            div()
                                .flex_none()
                                .h_full()
                                .pl_1()
                                .flex()
                                .items_center(),
                            self.linux_client_decorations(window),
                        )
                        .child(theme::brand()),
                    )
                    .when(self.inline_mac_window_controls(window), |header| {
                        #[cfg(not(target_os = "macos"))]
                        {
                            header.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .child(self.mac_window_controls(cx)),
                            )
                        }
                        #[cfg(target_os = "macos")]
                        {
                            header
                        }
                    })
                    .child(crate::shell::titlebar_drag_area(
                        div().flex_1().h_full(),
                        self.linux_client_decorations(window),
                    )),
            )
            .child(nav)
            .when_some(self.status.as_ref(), |rail, status| {
                rail.child(
                    div()
                        .flex_none()
                        .px_4()
                        .pb_2()
                        .text_size(px(theme::PREVIEW_SIZE))
                        .text_color(rgb(theme::palette().muted))
                        .child(status.clone()),
                )
            })
            .when(ready, |rail| {
                let last_sync = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.last_sync);
                let synced = !running && last_sync.is_some();
                let sync_status = if running {
                    "Syncing…".into()
                } else if let Some(last_sync) = last_sync {
                    format!("Synced {}", theme::relative_date(last_sync, now_millis()))
                } else {
                    "Not synced".into()
                };
                rail.child(
                    div()
                        .min_h(px(theme::FOOTER_HEIGHT))
                        .py_2()
                        .flex_none()
                        .px_3()
                        .border_t_1()
                        .border_color(rgb(theme::palette().rule))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(6.))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(if synced {
                                    theme::palette().success
                                } else {
                                    theme::palette().muted
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(theme::PREVIEW_SIZE))
                                .text_color(rgb(theme::palette().muted))
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(sync_status),
                        )
                        .child(
                            icon_control(
                                "settings",
                                "settings",
                                if self.settings_page.is_some() {
                                    "Close settings"
                                } else {
                                    "Settings"
                                },
                                &self.rail_focus[0],
                            )
                            .when(self.settings_page.is_some(), |button| {
                                button.bg(rgba(theme::palette().nav_selected))
                            })
                            .on_click(
                                cx.listener(|inbox, _, window, cx| {
                                    inbox.toggle_settings(window, cx)
                                }),
                            ),
                        )
                        .child(
                            icon_control(
                                "sync",
                                "sync",
                                if running { "Syncing…" } else { "Sync" },
                                &self.account_buttons[1],
                            )
                            .on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    inbox.account_buttons[1].focus(window);
                                    inbox.start_sync(cx);
                                },
                            )),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::NAV_ICON_SLOT;
    use crate::theme;

    #[test]
    fn pin_edit_row_keeps_title_width_at_worst_case() {
        // Mail rows sit inside the rail's px_3 horizontal inset.
        let available = theme::SIDEBAR_WIDTH - 2. * 12.;
        // Up, down and unpin buttons plus the row's gap_1.
        let actions = 3. * theme::CONTROL_HEIGHT + 4.;
        // The open row's px_2 and border on both sides, its icon slot and gap_2p5.
        let title_chrome = 2. * (8. + 1.) + NAV_ICON_SLOT + 10.;
        assert!(available - actions - title_chrome >= 40.);
    }
}
