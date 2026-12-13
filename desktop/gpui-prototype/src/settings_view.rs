//! Settings shell layout (left section rail + right section content router).

use emc2_gpui_prototype::{
    settings_sections::{Group, Section},
    updates::{self, UpdateStatus},
};
use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px, rgb, rgba};

use crate::{
    Inbox, now_millis,
    settings::SettingsField,
    sidebar::rail_control,
    theme::{self, AccentPreset},
    ui::{
        ActionKind, action_button as account_action, card as settings_card, icon_button,
        keep_pointer_focus, section_heading, segment_tab, segmented_group, setting_row,
        shortcut_hint, switch,
    },
};

const SETTINGS_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘,"
} else {
    "Ctrl+,"
};


impl Inbox {
    pub(crate) fn settings_view(&self, section: Section, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let filter_query = self.settings_pages.filter.as_str();
        let filter_active = self.settings_pages.active_field == Some(SettingsField::Filter);
        let filtered_groups: Vec<(Group, Vec<Section>)> = Group::ALL
            .into_iter()
            .filter_map(|group| {
                let items: Vec<Section> = group
                    .sections()
                    .filter(|item| item.matches_filter(filter_query))
                    .collect();
                (!items.is_empty()).then_some((group, items))
            })
            .collect();

        let filter_box = keep_pointer_focus(div().id("settings-filter-box"))
            .w_full()
            .h(px(theme::CONTROL_HEIGHT))
            .px_2p5()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(theme::CONTROL_RADIUS))
            .border_1()
            .border_color(rgb(if filter_active {
                palette.accent
            } else {
                palette.rule
            }))
            .tab_index(0)
            .focus(theme::focus_ring)
            .bg(rgb(palette.raised))
            .cursor_text()
            .on_click(cx.listener(|inbox, _, _, cx| {
                inbox.settings_pages.active_field = Some(SettingsField::Filter);
                cx.notify();
            }))
            .child(
                theme::icon("search")
                    .size(px(13.))
                    .flex_none()
                    .text_color(rgb(palette.muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .text_color(rgb(if filter_query.is_empty() {
                        palette.muted
                    } else {
                        palette.ink
                    }))
                    .child(if filter_query.is_empty() {
                        "Filter settings".to_owned()
                    } else if filter_active {
                        format!("{filter_query}▏")
                    } else {
                        filter_query.to_owned()
                    }),
            )
            .when(!filter_query.is_empty(), |box_el| {
                box_el.child(
                    keep_pointer_focus(div().id("settings-filter-clear"))
                        .size(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(theme::SEGMENT_RADIUS))
                        .text_color(rgb(palette.muted))
                        .hover(move |el| {
                            el.bg(rgb(palette.control_hover))
                                .text_color(rgb(palette.ink))
                        })
                        .cursor_pointer()
                        .child(theme::icon("close").size(px(11.)))
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.settings_pages.filter.clear();
                            cx.notify();
                        })),
                )
            });

        let rail = div()
            .id("settings-rail")
            .w(px(theme::SETTINGS_RAIL_WIDTH))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .px_3()
            .py_4()
            .border_r_1()
            .border_color(rgb(palette.rule))
            .bg(rgb(palette.frame))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .px_2()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(palette.ink))
                    .child("Settings"),
            )
            .child(filter_box)
            .when(filtered_groups.is_empty(), |rail| {
                rail.child(
                    div()
                        .px_2()
                        .py_3()
                        .text_size(px(theme::PREVIEW_SIZE))
                        .text_color(rgb(palette.muted))
                        .child("No matching settings"),
                )
            })
            .children(filtered_groups.into_iter().map(|(group, items)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .pt_1()
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_size(px(theme::META_SIZE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.muted))
                            .child(group.label()),
                    )
                    .children(items.into_iter().map(|item| {
                        keep_pointer_focus(rail_control(item.label(), item.icon(), item.label()))
                            .tab_index(0)
                            .border_1()
                            .focus(theme::focus_ring)
                            .when(item == section, |row| {
                                row.bg(rgba(palette.nav_selected))
                                    .text_color(rgb(palette.ink))
                                    .font_weight(FontWeight::MEDIUM)
                            })
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                inbox.select_settings_section(item, cx);
                            }))
                    }))
            }));

        let can_back = self.settings_pages.can_go_back();
        let can_forward = self.settings_pages.can_go_forward();
        let top_bar = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(palette.muted))
                    .child(section.group().label()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_button("settings-back", "back", "Previous settings section")
                            .when(!can_back, |b| b.opacity(0.4).cursor_default())
                            .when(can_back, |b| {
                                b.on_click(cx.listener(|inbox, _, _, cx| {
                                    inbox.settings_go_back(cx);
                                }))
                            }),
                    )
                    .child(
                        icon_button("settings-forward", "chevron-right", "Next settings section")
                            .when(!can_forward, |b| b.opacity(0.4).cursor_default())
                            .when(can_forward, |b| {
                                b.on_click(cx.listener(|inbox, _, _, cx| {
                                    inbox.settings_go_forward(cx);
                                }))
                            }),
                    )
                    .child(
                        icon_button("settings-close", "close", "Close settings").on_click(
                            cx.listener(|inbox, _, window, cx| {
                                inbox.toggle_settings(window, cx);
                            }),
                        ),
                    ),
            );

        let body = div()
            .id("settings-body")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px_8()
            .py_6()
            .child(
                div()
                    .max_w(px(theme::SETTINGS_MEASURE))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(top_bar)
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(palette.ink))
                                    .child(section.label()),
                            )
                            .child(
                                div()
                                    .text_size(px(theme::LABEL_SIZE))
                                    .text_color(rgb(palette.muted))
                                    .child(section.description()),
                            ),
                    )
                    .child(self.settings_content(section, cx)),
            );
        div().size_full().flex().child(rail).child(body)
    }

    fn appearance_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let dark = theme::is_dark();
        let active_accent = theme::accent_preset();
        let split = self.settings_pages.reading_pane_split;
        let compact = self.settings_pages.compact_density;

        let theme_card = |id: &'static str,
                          label: &'static str,
                          frame: u32,
                          pane: u32,
                          rule: u32,
                          accent: u32,
                          selected: bool| {
            keep_pointer_focus(div().id(id))
                .flex_1()
                .min_w(px(140.))
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(theme::CARD_RADIUS))
                .border_1()
                .border_color(rgb(if selected {
                    palette.accent
                } else {
                    palette.rule
                }))
                .bg(rgb(if selected {
                    palette.selected
                } else {
                    palette.raised
                }))
                .cursor_pointer()
                .tab_index(0)
                .focus(theme::focus_ring)
                .hover(move |card| {
                    if selected {
                        card
                    } else {
                        card.border_color(rgb(palette.control_border))
                    }
                })
                .child(
                    div()
                        .w_full()
                        .h(px(64.))
                        .p_1p5()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .bg(rgb(frame))
                        .border_1()
                        .border_color(rgb(rule))
                        .flex()
                        .gap_1p5()
                        .child(
                            div()
                                .w(px(28.))
                                .h_full()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .pt_1()
                                .child(div().h(px(5.)).w(px(18.)).rounded_full().bg(rgb(accent)))
                                .child(div().h(px(4.)).w_full().rounded_full().bg(rgb(rule)))
                                .child(div().h(px(4.)).w(px(20.)).rounded_full().bg(rgb(rule))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h_full()
                                .p_1p5()
                                .rounded(px(4.))
                                .bg(rgb(pane))
                                .border_1()
                                .border_color(rgb(rule))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().h(px(5.)).w(px(44.)).rounded_full().bg(rgb(rule)))
                                .child(div().h(px(4.)).w(px(64.)).rounded_full().bg(rgb(rule)))
                                .child(div().h(px(4.)).w(px(36.)).rounded_full().bg(rgb(accent))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_1()
                        .child(
                            div()
                                .text_size(px(theme::PREVIEW_SIZE))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(rgb(palette.ink))
                                .child(label),
                        )
                        .when(selected, |row| {
                            row.child(
                                theme::icon("check")
                                    .size(px(13.))
                                    .text_color(rgb(palette.accent)),
                            )
                        }),
                )
        };

        let pane_preview = |id: &'static str, label: &'static str, is_split: bool, selected: bool| {
            keep_pointer_focus(div().id(id))
                .flex_1()
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(theme::CARD_RADIUS))
                .border_1()
                .border_color(rgb(if selected {
                    palette.accent
                } else {
                    palette.rule
                }))
                .bg(rgb(if selected {
                    palette.selected
                } else {
                    palette.raised
                }))
                .cursor_pointer()
                .tab_index(0)
                .focus(theme::focus_ring)
                .hover(move |card| {
                    if selected {
                        card
                    } else {
                        card.border_color(rgb(palette.control_border))
                    }
                })
                .child(
                    div()
                        .w_full()
                        .h(px(46.))
                        .p_1p5()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .bg(rgb(palette.frame))
                        .border_1()
                        .border_color(rgb(palette.rule))
                        .flex()
                        .gap_1p5()
                        .child(
                            div()
                                .when(is_split, |d| d.w(px(52.)))
                                .when(!is_split, |d| d.flex_1())
                                .h_full()
                                .p_1()
                                .rounded(px(4.))
                                .bg(rgb(palette.pane))
                                .border_1()
                                .border_color(rgb(palette.rule))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().h(px(4.)).w_full().rounded_full().bg(rgb(palette.rule)))
                                .child(div().h(px(4.)).w(px(28.)).rounded_full().bg(rgb(palette.accent))),
                        )
                        .when(is_split, |box_el| {
                            box_el.child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .p_1()
                                    .rounded(px(4.))
                                    .bg(rgb(palette.pane))
                                    .border_1()
                                    .border_color(rgb(palette.rule))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().h(px(4.)).w(px(48.)).rounded_full().bg(rgb(palette.rule)))
                                    .child(div().h(px(4.)).w(px(32.)).rounded_full().bg(rgb(palette.rule))),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_1()
                        .child(
                            div()
                                .text_size(px(theme::PREVIEW_SIZE))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(rgb(palette.ink))
                                .child(label),
                        )
                        .when(selected, |row| {
                            row.child(
                                theme::icon("check")
                                    .size(px(13.))
                                    .text_color(rgb(palette.accent)),
                            )
                        }),
                )
        };

        let theme_section_card = settings_card(vec![
            setting_row(
                "Mode",
                Some("Switch between light and dark surfaces for this session.".into()),
                segmented_group([
                    segment_tab("theme-light", "Light", None, !dark).on_click(|_, _, cx| {
                        theme::set_dark(false);
                        cx.refresh_windows();
                    }),
                    segment_tab("theme-dark", "Dark", None, dark).on_click(|_, _, cx| {
                        theme::set_dark(true);
                        cx.refresh_windows();
                    }),
                ]),
            ),
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(theme::LABEL_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette.ink))
                        .child("Theme"),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap_3()
                        .child(
                            theme_card(
                                "theme-preview-light",
                                "Light",
                                theme::LIGHT.frame,
                                theme::LIGHT.pane,
                                theme::LIGHT.rule,
                                active_accent.swatch(false),
                                !dark,
                            )
                            .on_click(|_, _, cx| {
                                theme::set_dark(false);
                                cx.refresh_windows();
                            }),
                        )
                        .child(
                            theme_card(
                                "theme-preview-dark",
                                "Dark",
                                theme::DARK.frame,
                                theme::DARK.pane,
                                theme::DARK.rule,
                                active_accent.swatch(true),
                                dark,
                            )
                            .on_click(|_, _, cx| {
                                theme::set_dark(true);
                                cx.refresh_windows();
                            }),
                        ),
                )
                .into_any_element(),
            setting_row(
                "Accent",
                Some("Highlights active selections, buttons and focus indicators.".into()),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(AccentPreset::ALL.into_iter().map(|preset| {
                        let selected = preset == active_accent;
                        let color = preset.swatch(dark);
                        keep_pointer_focus(div().id(SharedString::from(format!(
                            "accent-swatch-{}",
                            preset.label().to_ascii_lowercase()
                        ))))
                        .size(px(24.))
                        .p(px(2.))
                        .rounded_full()
                        .border_2()
                        .border_color(if selected {
                            rgb(palette.ink).into()
                        } else {
                            gpui::transparent_black()
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .tab_index(0)
                        .focus(theme::focus_ring)
                        .hover(move |swatch| {
                            if selected {
                                swatch
                            } else {
                                swatch.border_color(rgb(palette.control_border))
                            }
                        })
                        .child(div().size(px(16.)).rounded_full().bg(rgb(color)))
                        .on_click(move |_, _, cx| {
                            theme::set_accent_preset(preset);
                            cx.refresh_windows();
                        })
                    })),
            ),
        ]);

        let window_card = settings_card(vec![
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(theme::LABEL_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette.ink))
                        .child("Reading pane"),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap_3()
                        .child(
                            pane_preview("pane-split", "Side by side", true, split).on_click(
                                cx.listener(|inbox, _, _, cx| {
                                    inbox.settings_pages.reading_pane_split = true;
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            pane_preview("pane-full", "Full width", false, !split).on_click(
                                cx.listener(|inbox, _, _, cx| {
                                    inbox.settings_pages.reading_pane_split = false;
                                    if let Some(open) = inbox.open {
                                        inbox.selected = open;
                                    }
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .into_any_element(),
            setting_row(
                "Density",
                Some("Adjust spacing in your mail list.".into()),
                segmented_group([
                    segment_tab("density-comfortable", "Comfortable", None, !compact).on_click(
                        cx.listener(|inbox, _, _, cx| {
                            inbox.settings_pages.compact_density = false;
                            cx.notify();
                        }),
                    ),
                    segment_tab("density-compact", "Compact", None, compact).on_click(
                        cx.listener(|inbox, _, _, cx| {
                            inbox.settings_pages.compact_density = true;
                            cx.notify();
                        }),
                    ),
                ]),
            ),
            setting_row(
                "Show sidebar",
                Some("Press [ to show or hide it at any time.".into()),
                switch("settings-sidebar", self.sidebar.open)
                    .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_sidebar(cx))),
            ),
        ]);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(theme_section_card)
            .child(section_heading("Window"))
            .child(window_card)
    }

    fn settings_content(&self, section: Section, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let accounts = self.rail_accounts();
        let value = |text: String| {
            div()
                .flex_none()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(rgb(palette.muted))
                .child(text)
        };
        let banner = self.settings_feedback_banner();
        let content = match section {
            Section::Accounts => self.accounts_section(cx),
            Section::Appearance => self.appearance_section(cx),
            Section::Templates => self.templates_section(cx),
            Section::Inbox => self.inbox_section(cx),
            Section::Sorting => self.sorting_section(cx),
            Section::Branding => self.branding_section(cx),
            Section::Notifications => self.notifications_section(cx),
            Section::Agents => self.agents_section(cx),
            Section::Connections => self.connections_section(cx),
            Section::PhoneAccess => self.phone_access_section(cx),
            Section::Privacy
            | Section::Interaction
            | Section::Reminders
            | Section::About => {
                let rows: Vec<gpui::AnyElement> = match section {
                    Section::Privacy => vec![
                        setting_row(
                            "Hide personal information",
                            Some(
                                "Hides names, addresses and mail text until you turn it off."
                                    .into(),
                            ),
                            switch("settings-privacy", self.settings.privacy).on_click(
                                cx.listener(|inbox, _, _, cx| {
                                    inbox.update_reader_settings(true, cx)
                                }),
                            ),
                        ),
                        setting_row(
                            "Load remote images",
                            Some(
                                if self.settings.privacy {
                                    "Shown only for this privacy session."
                                } else {
                                    "Saved on this computer."
                                }
                                .into(),
                            ),
                            switch("settings-images", self.settings.images()).on_click(
                                cx.listener(|inbox, _, _, cx| {
                                    inbox.update_reader_settings(false, cx)
                                }),
                            ),
                        ),
                    ],
                    Section::Interaction => [
                        ("Settings", SETTINGS_SHORTCUT),
                        ("Show or hide the sidebar", "["),
                        ("All accounts, or account 1 to 9", "0–9"),
                        ("Move through mail", "↑ ↓"),
                        ("Open mail", "Enter"),
                        ("Archive", "E"),
                        ("Move to Inbox", "V"),
                        ("Reply or forward", "R  F"),
                        ("Compose", "C"),
                        ("Close", "Esc"),
                    ]
                    .into_iter()
                    .map(|(label, key)| setting_row(label, None, shortcut_hint(key.into())))
                    .collect(),
                    Section::Reminders => {
                        let now = now_millis();
                        let reminders = self
                            .snapshot
                            .as_ref()
                            .map_or(&[][..], |snapshot| &snapshot.reply_reminders);
                        let waiting = reminders
                            .iter()
                            .filter(|reminder| reminder.waiting())
                            .count();
                        let due = reminders
                            .iter()
                            .filter(|reminder| reminder.due(now))
                            .count();
                        vec![
                            setting_row(
                                "Waiting for a reply",
                                Some("Sent mail with a reminder and no answer yet.".into()),
                                value(waiting.to_string()),
                            ),
                            setting_row(
                                "Due now",
                                Some("Shown beside Waiting in the sidebar.".into()),
                                value(due.to_string()),
                            ),
                        ]
                    }
                    Section::About => {
                        let update_control = match &self.update_status {
                            UpdateStatus::Available(update) => {
                                let url = update.download_url.clone();
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        account_action(
                                            "settings-download-update",
                                            "Download",
                                            &self.update_focus[0],
                                            ActionKind::Primary,
                                            true,
                                        )
                                        .on_click(move |_, _, cx| cx.open_url(&url)),
                                    )
                                    .child(
                                        account_action(
                                            "settings-check-updates",
                                            "Check again",
                                            &self.update_focus[1],
                                            ActionKind::Secondary,
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|inbox, _, _, cx| inbox.check_updates(cx)),
                                        ),
                                    )
                                    .into_any_element()
                            }
                            _ => account_action(
                                "settings-check-updates",
                                "Check for updates",
                                &self.update_focus[1],
                                ActionKind::Secondary,
                                !self.update_status.is_checking(),
                            )
                            .on_click(cx.listener(|inbox, _, _, cx| inbox.check_updates(cx)))
                            .into_any_element(),
                        };
                        vec![
                    setting_row(
                        "Version",
                        None,
                        value(format!("Emc² {}", updates::app_version())),
                    ),
                    setting_row(
                        "Updates",
                        Some(self.update_status.description(self.update_channel).into()),
                        update_control,
                    ),
                    setting_row(
                        "Receive nightly updates",
                        Some(
                            "Nightlies can be less reliable and use the same local data. Back up first. Switching back to stable does not downgrade the app."
                                .into(),
                        ),
                        switch(
                            "settings-nightly-channel",
                            self.update_channel.is_nightly(),
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_update_channel(cx))),
                    ),
                    setting_row(
                        "Storage",
                        Some("Mail, accounts and settings stay encrypted on this computer.".into()),
                        value(format!(
                            "{} account{}",
                            accounts.len(),
                            if accounts.len() == 1 { "" } else { "s" }
                        )),
                    ),
                ]
                    }
                    Section::Accounts
                    | Section::Appearance
                    | Section::Templates
                    | Section::Inbox
                    | Section::Sorting
                    | Section::Branding
                    | Section::Notifications
                    | Section::Agents
                    | Section::Connections
                    | Section::PhoneAccess => unreachable!(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(settings_card(rows))
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(banner, |container, banner| container.child(banner))
            .child(content)
    }

}
