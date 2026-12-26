#[cfg(not(target_os = "macos"))]
use emc2_gpui_prototype::sidebar_layout::WindowControlsStyle;
use emc2_gpui_prototype::{
    custom_themes::{CustomTheme, MAX_CUSTOM_THEMES, PaletteField, ThemeScheme},
    sidebar_layout::{
        AccentColor, AppearanceMode, Density, DesignSystem, ReaderToolbarMode, ReadingPane,
        ThemePreset, ViewportEdges, WindowTransparency,
    },
};
use gpui::{
    AnyElement, BoxShadow, Context, Div, FontWeight, SharedString, div, point, prelude::*, px, rgb,
    rgba,
};

use crate::{
    Inbox,
    motion::{self, Reveal},
    theme,
    ui::{
        ActionKind, ControlTooltip, compact_button, keep_pointer_focus, section_heading,
        segment_tab, segmented_group, setting_row, switch,
    },
};

use super::{settings_card, theme_editor};

const OPACITY_STEP: u8 = 5;

fn design_system_choice_card(
    system: DesignSystem,
    active: bool,
) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    let dark = theme::is_dark();
    let (preview_radius, pill_radius, border_color, shadow) = match system {
        DesignSystem::Minimal => (
            6.,
            4.,
            gpui::Hsla::from(rgb(palette.rule)),
            Vec::new(),
        ),
        DesignSystem::Skeuomorphic => (
            9.,
            6.,
            if dark {
                rgba(0xffffff2c).into()
            } else {
                rgba(0x00000030).into()
            },
            vec![
                BoxShadow {
                    color: if dark {
                        rgba(0xffffff28).into()
                    } else {
                        rgba(0xffffffd8).into()
                    },
                    offset: point(px(0.), px(-1.)),
                    blur_radius: px(theme::HARD_SHADOW_BLUR),
                    spread_radius: px(0.),
                },
                BoxShadow {
                    color: if dark {
                        rgba(0x00000090).into()
                    } else {
                        rgba(0x00000034).into()
                    },
                    offset: point(px(0.), px(2.)),
                    blur_radius: px(5.),
                    spread_radius: px(0.),
                },
            ],
        ),
        DesignSystem::Glass => (
            11.,
            8.,
            if dark {
                rgba(0xffffff3c).into()
            } else {
                rgba(0xffffffb8).into()
            },
            vec![BoxShadow {
                color: if dark {
                    rgba(0x00000048).into()
                } else {
                    rgba(0x0f172a18).into()
                },
                offset: point(px(0.), px(4.)),
                blur_radius: px(10.),
                spread_radius: px(0.),
            }],
        ),
        DesignSystem::Brutalist => (
            0.,
            0.,
            rgb(palette.ink).into(),
            vec![BoxShadow {
                color: rgb(palette.ink).into(),
                offset: point(px(2.5), px(2.5)),
                blur_radius: px(theme::HARD_SHADOW_BLUR),
                spread_radius: px(0.),
            }],
        ),
        DesignSystem::Soft => (
            13.,
            9.,
            if dark {
                rgba(0xffffff14).into()
            } else {
                rgba(0x00000010).into()
            },
            vec![BoxShadow {
                color: if dark {
                    rgba(0x00000055).into()
                } else {
                    rgba(0x18181b1a).into()
                },
                offset: point(px(0.), px(4.)),
                blur_radius: px(12.),
                spread_radius: px(0.),
            }],
        ),
    };

    let preview_surface = if system == DesignSystem::Glass {
        theme::glass_fill(palette.raised, if dark { 0x99 } else { 0xc8 })
    } else {
        rgb(palette.raised).into()
    };

    keep_pointer_focus(div().id(SharedString::from(format!(
        "appearance-design-system-{}",
        system.id()
    ))))
    .flex_1()
    .min_w_0()
    .p_2()
    .rounded(px(theme::card_radius()))
    .border_1()
    .border_color(if active {
        rgb(palette.accent).into()
    } else {
        theme::surface_border(palette)
    })
    .bg(rgb(if active {
        palette.selected
    } else {
        palette.pane
    }))
    .flex()
    .flex_col()
    .items_center()
    .gap_1p5()
    .cursor_pointer()
    .tab_index(0)
    .focus(theme::focus_ring)
    .when(!active, |card| {
        card.hover(|card| card.bg(rgb(palette.control_hover)))
    })
    .child(
        div()
            .w_full()
            .h(px(46.))
            .p(px(6.))
            .rounded(px(preview_radius))
            .when(system == DesignSystem::Brutalist, |el| el.border_2())
            .when(system != DesignSystem::Brutalist, |el| el.border_1())
            .border_color(border_color)
            .bg(preview_surface)
            .shadow(shadow)
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .h(px(7.))
                            .w(px(28.))
                            .rounded(px(pill_radius))
                            .bg(rgb(palette.accent)),
                    )
                    .child(
                        div()
                            .h(px(7.))
                            .w(px(14.))
                            .rounded(px(pill_radius))
                            .border_1()
                            .border_color(border_color)
                            .bg(rgb(palette.soft)),
                    ),
            )
            .child(
                div()
                    .h(px(6.))
                    .w_full()
                    .rounded(px(pill_radius))
                    .bg(rgb(palette.soft)),
            ),
    )
    .child(
        div()
            .w_full()
            .truncate()
            .text_center()
            .text_size(px(theme::PREVIEW_SIZE))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if active { palette.ink } else { palette.muted }))
            .child(system.label()),
    )
}

fn theme_choice_card(
    id: SharedString,
    label: SharedString,
    active: bool,
    frame_color: u32,
    raised_color: u32,
    pane_color: u32,
    accent_color: u32,
    rule_color: u32,
) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id))
        .flex_1()
        .min_w_0()
        .p_2()
        .rounded(px(theme::card_radius()))
        .border_1()
        .border_color(if active {
            rgb(palette.accent).into()
        } else {
            theme::surface_border(palette)
        })
        .bg(rgb(if active {
            palette.selected
        } else {
            palette.pane
        }))
        .flex()
        .flex_col()
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .when(!active, |card| {
            card.hover(|card| card.bg(rgb(palette.control_hover)))
        })
        .child(
            div()
                .w_full()
                .h(px(44.))
                .p(px(5.))
                .rounded(px(theme::control_radius()))
                .border_1()
                .border_color(rgb(rule_color))
                .bg(rgb(frame_color))
                .flex()
                .gap_1()
                .child(
                    div()
                        .w(px(18.))
                        .h_full()
                        .rounded(px(theme::segment_radius()))
                        .bg(rgb(raised_color)),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .rounded(px(theme::segment_radius()))
                        .bg(rgb(pane_color))
                        .border_l_2()
                        .border_color(rgb(accent_color)),
                ),
        )
        .child(
            div()
                .w_full()
                .truncate()
                .text_center()
                .text_size(px(theme::PREVIEW_SIZE))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if active { palette.ink } else { palette.muted }))
                .child(label),
        )
}
/// Dims choices that a live theme preview would override, so a click on them
/// never looks ignored.
fn unavailable_while_editing(editing: bool, choices: impl IntoElement) -> Div {
    let t = motion::toggle("theme-preview-active", editing);
    div()
        .relative()
        .w_full()
        .flex()
        .flex_col()
        .opacity(1. - 0.55 * t)
        .child(choices)
        .when(editing, |group| group.child(motion::shield()))
}

impl Inbox {
    pub(crate) fn appearance_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let prefs = self.sidebar.appearance;
        let dark = theme::is_dark();
        let scheme = ThemeScheme::from_dark(dark);
        let selected_custom: Option<CustomTheme> = self.custom_themes.active_theme().cloned();
        let library_full = self.custom_themes.is_full();
        // The editor paints its own palette over the app until it closes.
        let editing = matches!(
            self.settings_pages.theme_dialog,
            Some(theme_editor::ThemeDialog::Editor(_))
        );

        let mode_row = setting_row(
            "Mode",
            Some("Follow the system appearance, or choose light or dark.".into()),
            segmented_group(AppearanceMode::ALL.into_iter().map(|mode| {
                segment_tab(
                    SharedString::from(format!("appearance-mode-{}", mode.id())),
                    mode.label(),
                    None,
                    prefs.mode == mode,
                )
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.set_appearance_mode(mode, cx);
                    // While a theme is being edited, show that mode's palette.
                    let dark = match mode {
                        AppearanceMode::System => inbox.system_dark,
                        AppearanceMode::Light => false,
                        AppearanceMode::Dark => true,
                    };
                    inbox.set_theme_editor_scheme(ThemeScheme::from_dark(dark), cx);
                }))
            })),
        );

        let mut theme_cards: Vec<AnyElement> = ThemePreset::ALL
            .into_iter()
            .map(|preset| {
                let active = selected_custom.is_none() && prefs.theme == preset;
                let preview = theme::palette_for(dark, preset, prefs.accent);
                theme_choice_card(
                    SharedString::from(format!("appearance-theme-{}", preset.id())),
                    SharedString::from(preset.label(dark)),
                    active,
                    preview.frame,
                    preview.raised,
                    preview.pane,
                    preview.accent,
                    preview.rule,
                )
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.set_theme_preset(preset, cx);
                }))
                .into_any_element()
            })
            .collect();

        for custom in &self.custom_themes.themes {
            let active = self.custom_themes.active_id.as_deref() == Some(custom.id.as_str());
            let custom_pal = custom.palettes.for_scheme(scheme);
            let theme_id = custom.id.clone();
            theme_cards.push(
                theme_choice_card(
                    SharedString::from(format!("appearance-custom-{}", custom.id)),
                    SharedString::from(custom.name.clone()),
                    active,
                    custom_pal.color_u32(PaletteField::Canvas),
                    custom_pal.color_u32(PaletteField::Raised),
                    custom_pal.color_u32(PaletteField::Surface),
                    custom_pal.color_u32(PaletteField::Accent),
                    custom_pal.color_u32(PaletteField::Border),
                )
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.set_custom_theme(theme_id.clone(), cx);
                }))
                .into_any_element(),
            );
        }

        let mut theme_rows = Vec::new();
        while !theme_cards.is_empty() {
            let take = theme_cards.len().min(4);
            let mut row_items: Vec<AnyElement> = theme_cards.drain(..take).collect();
            while row_items.len() < 4 {
                row_items.push(div().flex_1().min_w_0().into_any_element());
            }
            theme_rows.push(div().w_full().flex().items_start().gap_2().children(row_items));
        }

        let create_source = selected_custom.clone();
        let library_actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                compact_button(
                    "appearance-create-theme",
                    "Create theme",
                    ActionKind::Secondary,
                    !library_full,
                )
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.open_create_theme(create_source.clone(), cx);
                })),
            )
            .child(
                compact_button(
                    "appearance-import-theme",
                    "Import theme",
                    ActionKind::Secondary,
                    !library_full,
                )
                .on_click(cx.listener(|inbox, _, _, cx| {
                    inbox.open_import_theme(cx);
                })),
            );

        let selected_actions = selected_custom.as_ref().map(|custom| {
            let for_edit = custom.clone();
            let for_dup = custom.clone();
            let for_export = custom.clone();
            let for_delete = custom.clone();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    compact_button(
                        "appearance-edit-theme",
                        "Edit theme",
                        ActionKind::Secondary,
                        true,
                    )
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        inbox.open_edit_theme(for_edit.clone(), cx);
                    })),
                )
                .child(
                    compact_button(
                        "appearance-duplicate-theme",
                        "Duplicate theme",
                        ActionKind::Secondary,
                        !library_full,
                    )
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        inbox.open_create_theme(Some(for_dup.clone()), cx);
                    })),
                )
                .child(
                    compact_button(
                        "appearance-export-theme",
                        "Export theme",
                        ActionKind::Secondary,
                        true,
                    )
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        inbox.export_custom_theme(for_export.clone(), cx);
                    })),
                )
                .child(
                    compact_button(
                        "appearance-delete-theme",
                        "Delete theme",
                        ActionKind::Secondary,
                        true,
                    )
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        inbox.open_delete_theme(for_delete.clone(), cx);
                    })),
                )
        });

        let theme_row = div()
            .w_full()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(theme::LABEL_SIZE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.ink))
                            .child("Theme"),
                    )
                    .child(
                        div()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child(
                                "Tints the window frame and sidebar while keeping mail neutral.",
                            ),
                    ),
            )
            .child(unavailable_while_editing(
                editing,
                div().w_full().flex().flex_col().gap_2().children(theme_rows),
            ))
            .child(library_actions)
            .when(library_full, |container| {
                container.child(
                    div()
                        .text_size(px(theme::PREVIEW_SIZE))
                        .text_color(rgb(palette.muted))
                        .child(format!(
                            "{MAX_CUSTOM_THEMES} custom themes saved. Delete one to make room."
                        )),
                )
            })
            .when_some(selected_actions, |container, actions| {
                container.child(actions)
            })
            .into_any_element();

        let design_system_cards: Vec<AnyElement> = DesignSystem::ALL
            .into_iter()
            .map(|system| {
                design_system_choice_card(system, prefs.design_system == system)
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        inbox.set_design_system(system, cx);
                    }))
                    .into_any_element()
            })
            .collect();

        let design_system_row = div()
            .w_full()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(theme::LABEL_SIZE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.ink))
                            .child("Design system"),
                    )
                    .child(
                        div()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child(prefs.design_system.summary()),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap_2()
                    .children(design_system_cards),
            )
            .into_any_element();

        let mut card_rows = vec![mode_row, design_system_row, theme_row];
        let accent_shown = selected_custom.is_none();
        if motion::popover("appearance-accent", accent_shown).is_some() {
            let accent_row = setting_row(
                "Accent",
                Some(SharedString::from(format!(
                    "{} accent for primary actions and selection.",
                    prefs.accent.label()
                ))),
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(AccentColor::ALL.into_iter().map(|accent| {
                        let active = prefs.accent == accent;
                        let swatch = theme::accent_swatch(accent, dark);
                        let label = accent.label();
                        keep_pointer_focus(div().id(SharedString::from(format!(
                            "appearance-accent-{}",
                            accent.id()
                        ))))
                        .size(px(26.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_2()
                        .border_color(if active {
                            rgb(palette.accent).into()
                        } else {
                            gpui::transparent_black()
                        })
                        .cursor_pointer()
                        .tab_index(0)
                        .focus(theme::focus_ring)
                        .when(!active, |item| {
                            item.hover(|item| item.border_color(rgb(palette.control_border)))
                        })
                        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.set_accent_color(accent, cx);
                        }))
                        .child(div().size(px(18.)).rounded_full().bg(rgb(swatch)))
                    })),
            );
            let accent_row = unavailable_while_editing(editing, accent_row);
            card_rows.push(motion::collapse("appearance-accent", accent_shown, || accent_row));
        }

        let sidebar_row = setting_row(
            "Show sidebar",
            Some("Press [ to show or hide it at any time.".into()),
            switch("settings-sidebar", self.sidebar.open)
                .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_sidebar(cx))),
        );
        card_rows.push(sidebar_row);

        let animations_row = setting_row(
            "Animations",
            Some("Animate toggles, tabs, menus, and sidebar transitions.".into()),
            switch("appearance-animations", prefs.animations)
                .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_animations(cx))),
        );
        card_rows.push(animations_row);

        let mut window_rows: Vec<AnyElement> = Vec::new();

        window_rows.push(setting_row(
            "Transparency",
            Some("Tint the window frame while keeping reading panes solid.".into()),
            segmented_group(
                WindowTransparency::choices(cfg!(target_os = "macos"))
                    .iter()
                    .copied()
                    .map(|mode| {
                segment_tab(
                    SharedString::from(format!("appearance-transparency-{}", mode.id())),
                    mode.label(),
                    None,
                    prefs.transparency == mode,
                )
                .on_click(cx.listener(move |inbox, _, window, cx| {
                    inbox.set_window_transparency(mode, window, cx);
                }))
            })),
        ));

        let translucent = prefs.transparency != WindowTransparency::Off;
        if motion::popover("appearance-opacity", translucent).is_some() {
            let opacity = prefs.window_opacity;
            let dec = opacity.saturating_sub(OPACITY_STEP);
            let inc = (opacity + OPACITY_STEP).min(100);
            let track = div()
                .w(px(147.))
                .h(px(16.))
                .flex()
                .items_center()
                .children((0..=20u8).map(|step| {
                    let pct = step * OPACITY_STEP;
                    let filled = pct <= opacity;
                    let is_thumb = (opacity / OPACITY_STEP) == step;
                    keep_pointer_focus(div().id(SharedString::from(format!(
                        "appearance-opacity-{pct}"
                    ))))
                    .w(px(7.))
                    .h(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |inbox, _, _, cx| {
                            inbox.set_window_opacity(pct, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        move |inbox, event: &gpui::MouseMoveEvent, _, cx| {
                            if event.dragging() && inbox.sidebar.appearance.window_opacity != pct {
                                inbox.set_window_opacity(pct, cx);
                            }
                        },
                    ))
                    .child(if is_thumb {
                        div()
                            .size(px(12.))
                            .rounded_full()
                            .bg(rgb(palette.accent))
                            .border_1()
                            .border_color(rgb(palette.pane))
                    } else {
                        div().w_full().h(px(4.)).bg(rgb(if filled {
                            palette.accent
                        } else {
                            palette.rule
                        }))
                    })
                }));

            window_rows.push(motion::collapse("appearance-opacity", translucent, || setting_row(
                "Window opacity",
                Some("Adjust how opaque the translucent window frame appears.".into()),
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        compact_button(
                            "appearance-opacity-dec",
                            "-",
                            ActionKind::Secondary,
                            opacity > 0,
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.set_window_opacity(dec, cx);
                        })),
                    )
                    .child(track)
                    .child(
                        compact_button(
                            "appearance-opacity-inc",
                            "+",
                            ActionKind::Secondary,
                            opacity < 100,
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.set_window_opacity(inc, cx);
                        })),
                    )
                    .child(
                        div()
                            .w(px(36.))
                            .text_right()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child(format!("{opacity}%")),
                    ),
            )));
        }

        window_rows.push(setting_row(
            "Reading pane",
            Some("Open messages beside the list or across the full window width.".into()),
            segmented_group(ReadingPane::ALL.into_iter().map(|pane| {
                segment_tab(
                    SharedString::from(format!("appearance-reading-{}", pane.id())),
                    pane.label(),
                    None,
                    prefs.reading_pane == pane,
                )
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.set_reading_pane(pane, cx);
                }))
            })),
        ));

        let full_width = prefs.reading_pane == ReadingPane::FullWidth;
        if motion::popover("appearance-reader-toolbar", full_width).is_some() {
            window_rows.push(motion::collapse("appearance-reader-toolbar", full_width, || setting_row(
                "Full-width reader toolbar",
                Some("Choose how navigation and actions appear above a full-width message.".into()),
                segmented_group(ReaderToolbarMode::ALL.into_iter().map(|mode| {
                    segment_tab(
                        SharedString::from(format!("appearance-reader-toolbar-{}", mode.id())),
                        mode.label(),
                        None,
                        prefs.reader_toolbar == mode,
                    )
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        inbox.set_reader_toolbar(mode, cx);
                    }))
                })),
            )));
        }

        window_rows.push(setting_row(
            "Viewport edges",
            Some("Inset rounds the working pane inside the frame; flush fills edge to edge.".into()),
            segmented_group(ViewportEdges::ALL.into_iter().map(|edges| {
                segment_tab(
                    SharedString::from(format!("appearance-viewport-edges-{}", edges.id())),
                    edges.label(),
                    None,
                    prefs.viewport_edges == edges,
                )
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.set_viewport_edges(edges, cx);
                }))
            })),
        ));

        window_rows.push(setting_row(
            "Density",
            Some("Choose comfortable or compact row spacing in the list and sidebar.".into()),
            segmented_group(Density::ALL.into_iter().map(|density| {
                segment_tab(
                    SharedString::from(format!("appearance-density-{}", density.id())),
                    density.label(),
                    None,
                    prefs.density == density,
                )
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.set_density(density, cx);
                }))
            })),
        ));

        #[cfg(not(target_os = "macos"))]
        {
            window_rows.push(setting_row(
                "Window controls",
                Some(if cfg!(windows) {
                    "Choose macOS traffic lights after the Emc² logo or Windows caption buttons."
                        .into()
                } else {
                    "Choose macOS traffic lights after the Emc² logo or your desktop's native controls."
                        .into()
                }),
                segmented_group(WindowControlsStyle::ALL.into_iter().map(|style| {
                    segment_tab(
                        SharedString::from(format!("appearance-window-controls-{}", style.id())),
                        style.label(),
                        None,
                        prefs.window_controls == style,
                    )
                    .on_click(cx.listener(move |inbox, _, window, cx| {
                        inbox.set_window_controls(style, window, cx);
                    }))
                })),
            ));
            if cfg!(windows) || prefs.window_controls == WindowControlsStyle::MacOs {
                let right_desc = if prefs.window_controls == WindowControlsStyle::MacOs {
                    "Place Mac window buttons in the top-right corner instead of after the Emc² logo."
                } else {
                    "Place window controls in the top-right corner of the frame."
                };
                window_rows.push(setting_row(
                    "Show on the right",
                    Some(right_desc.into()),
                    switch(
                        "appearance-window-controls-right",
                        prefs.window_controls_right,
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| {
                        inbox.toggle_window_controls_right(cx);
                    })),
                ));
            }
        }
        #[cfg(target_os = "macos")]
        {
            window_rows.push(setting_row(
                "Window controls",
                Some("macOS uses native traffic lights in the top-left corner.".into()),
                div()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .text_color(rgb(palette.muted))
                    .child("Native macOS"),
            ));
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(settings_card(card_rows))
            .when_some(
                motion::held(
                    "theme-dialog",
                    self.settings_pages.theme_dialog.as_ref(),
                    motion::popover,
                ),
                |container, (dialog, _)| {
                    container.reveal(
                        "theme-dialog",
                        self.settings_pages.theme_dialog.is_some(),
                        12.,
                        |slot| slot.child(self.theme_dialog_card(&dialog, cx)),
                    )
                },
            )
            .child(section_heading("Window and layout"))
            .child(settings_card(window_rows))
    }
}
