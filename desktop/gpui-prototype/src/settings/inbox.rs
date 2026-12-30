use emc2_gpui_prototype::sidebar_layout::{PinKind, SidebarPin, StartupView, pin_title};
use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px, rgb};

use crate::{Inbox, theme};

use super::{
    ActionKind, SavedViewRename, SettingsField, compact_button, section_heading, segment_tab,
    segmented_group, setting_row, settings_card, switch, toggle_chip,
};

impl Inbox {
    /// Coalesces ordinary startup, Settings and retry requests.
    pub(crate) fn fetch_saved_views(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.saved_views_loading {
            return;
        }
        self.reload_saved_views(cx);
    }

    /// A successful mutation supersedes even an in-flight read of the previous list.
    fn reload_saved_views(&mut self, cx: &mut Context<Self>) {
        self.settings_pages.saved_views_version += 1;
        let version = self.settings_pages.saved_views_version;
        self.settings_pages.saved_views_loading = true;
        self.settings_pages.saved_views_error = false;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.saved_views() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                if version != inbox.settings_pages.saved_views_version {
                    return;
                }
                inbox.settings_pages.saved_views_loading = false;
                match result {
                    Ok(views) => {
                        inbox.settings_pages.saved_views_error = false;
                        inbox.settings_pages.saved_views = Some(views);
                        if inbox.active_pin_unavailable() {
                            inbox.invalidate_active_pin(cx);
                        }
                        inbox.apply_startup_saved_view_if_pending(cx);
                    }
                    Err(_) => {
                        inbox.settings_pages.saved_views_error = true;
                        inbox.settings_pages.error =
                            Some("Saved views could not be loaded.".to_owned());
                        if inbox.take_pending_startup().is_some() {
                            inbox.fallback_to_inbox(cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn commit_saved_view_rename(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let Some(rename) = self.settings_pages.renaming_view.clone() else {
            return;
        };
        let trimmed = rename.name.trim().to_owned();
        if trimmed.is_empty() {
            self.settings_pages.error = Some("Enter a name for the saved view.".to_owned());
            cx.notify();
            return;
        }
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.rename_saved_view(&csrf, &rename.id, rename.revision, &trimmed)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(_) => {
                        inbox.settings_pages.renaming_view = None;
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status = Some("Saved view renamed.".to_owned());
                        inbox.reload_saved_views(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_saved_view(&mut self, id: String, revision: u64, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let delete_id = id.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_saved_view(&csrf, &delete_id, revision) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        let mut sidebar_changed = false;
                        if inbox.sidebar.inbox.is_pinned(&id) {
                            inbox.sidebar.inbox.set_pinned(&id, false);
                            sidebar_changed = true;
                        }
                        if inbox.sidebar.inbox.startup == StartupView::Saved(id.clone()) {
                            inbox.sidebar.inbox.startup = StartupView::Inbox;
                            sidebar_changed = true;
                            inbox.settings_pages.status = Some(
                                "Saved view deleted. Opening view reset to Inbox.".to_owned(),
                            );
                        }
                        if sidebar_changed {
                            inbox.save_sidebar();
                        }
                        if let Some(views) = inbox.settings_pages.saved_views.as_mut() {
                            views.retain(|view| view.id != id);
                        }
                        if inbox.settings_pages.status.is_none() {
                            inbox.settings_pages.status = Some("Saved view deleted.".to_owned());
                        }
                        inbox.invalidate_deleted_pin(&SidebarPin::Saved(id.clone()), cx);
                        inbox.reload_saved_views(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_startup_view(&mut self, startup: StartupView, cx: &mut Context<Self>) {
        if self.sidebar.inbox.startup != startup {
            self.sidebar.inbox.startup = startup;
            self.save_sidebar();
            cx.notify();
        }
    }

    fn toggle_pin(&mut self, pin: SidebarPin, cx: &mut Context<Self>) {
        let next = !self.sidebar.inbox.is_pin(&pin);
        self.sidebar.inbox.set_pin(pin, next);
        self.save_sidebar();
        cx.notify();
    }

    fn toggle_unified_inbox_account(&mut self, account_id: String, cx: &mut Context<Self>) {
        let included = self.sidebar.inbox.is_account_excluded(&account_id);
        self.sidebar.inbox.set_account_included(&account_id, included);
        self.save_sidebar();
        self.refresh_inbox_scope(cx);
        cx.notify();
    }

    pub(crate) fn inbox_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let busy = self.settings_pages.busy;
        let startup = &self.sidebar.inbox.startup;
        let saved_views = self.settings_pages.saved_views.as_deref().unwrap_or(&[]);
        let unavailable_startup = match startup {
            StartupView::Saved(id) => self
                .resolve_sidebar_pin(&SidebarPin::Saved(id.clone()))
                .is_none(),
            _ => false,
        };
        let startup_saved_views: Vec<_> = saved_views
            .iter()
            .enumerate()
            .filter(|(_, view)| {
                self.resolve_sidebar_pin(&SidebarPin::Saved(view.id.clone()))
                    .is_some()
            })
            .collect();

        let mut startup_rows: Vec<AnyElement> = vec![setting_row(
            "Opening view",
            unavailable_startup.then(|| {
                if self.settings_pages.saved_views_loading {
                    SharedString::from("Loading saved view…")
                } else {
                    SharedString::from("Selected saved view is unavailable; Inbox will open instead.")
                }
            }),
            segmented_group([
                segment_tab(
                    "startup-attention",
                    "Needs attention",
                    None,
                    *startup == StartupView::Attention,
                )
                .on_click(cx.listener(|inbox, _, _, cx| {
                    inbox.set_startup_view(StartupView::Attention, cx);
                })),
                segment_tab(
                    "startup-inbox",
                    "Inbox",
                    None,
                    *startup == StartupView::Inbox,
                )
                .on_click(cx.listener(|inbox, _, _, cx| {
                    inbox.set_startup_view(StartupView::Inbox, cx);
                })),
                segment_tab(
                    "startup-today",
                    "Today",
                    None,
                    *startup == StartupView::Today,
                )
                .on_click(cx.listener(|inbox, _, _, cx| {
                    inbox.set_startup_view(StartupView::Today, cx);
                })),
            ]),
        )];

        if !startup_saved_views.is_empty() {
            startup_rows.push(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child("Or open a saved view on startup"),
                    )
                    .child(div().flex().flex_wrap().gap_2().children(
                        startup_saved_views.iter().map(|(index, view)| {
                            let index = *index;
                            let view_id = view.id.clone();
                            let active = *startup == StartupView::Saved(view.id.clone());
                            let label = pin_title(
                                PinKind::SavedView,
                                index,
                                &view.name,
                                self.settings.privacy,
                            );
                            toggle_chip(
                                SharedString::from(format!("startup-saved-{index}")),
                                label,
                                active,
                            )
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                inbox.set_startup_view(StartupView::Saved(view_id.clone()), cx);
                            }))
                        }),
                    ))
                    .into_any_element(),
            );
        }

        let view_rows: Vec<AnyElement> = if self.settings_pages.saved_views_loading
            && self.settings_pages.saved_views.is_none()
        {
            vec![crate::ui::skeleton_row("saved-views")]
        } else if self.settings_pages.saved_views_error && saved_views.is_empty() {
            vec![setting_row(
                "Saved views could not be loaded",
                Some("Reopen Inbox settings to try again.".into()),
                compact_button("retry-saved-views", "Retry", ActionKind::Secondary, true).on_click(
                    cx.listener(|inbox, _, _, cx| {
                        inbox.fetch_saved_views(cx);
                    }),
                ),
            )]
        } else if saved_views.is_empty() {
            vec![setting_row(
                "No saved views yet",
                Some("Save a view from the mail toolbar to pin it here.".into()),
                div(),
            )]
        } else {
            saved_views
                .iter()
                .enumerate()
                .map(|(index, view)| {
                    let is_renaming = self
                        .settings_pages
                        .renaming_view
                        .as_ref()
                        .is_some_and(|r| r.id == view.id);
                    if is_renaming {
                        let name = self
                            .settings_pages
                            .renaming_view
                            .as_ref()
                            .map(|r| r.name.clone())
                            .unwrap_or_default();
                        div()
                            .w_full()
                            .px_4()
                            .py_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(self.settings_text_box(
                                "rename-view-input",
                                SettingsField::SavedViewRename,
                                &name,
                                "Saved view name",
                                false,
                                false,
                                cx,
                            )))
                            .child(
                                compact_button(
                                    "rename-view-save",
                                    "Save",
                                    ActionKind::Primary,
                                    !busy,
                                )
                                .on_click(cx.listener(
                                    |inbox, _, _, cx| {
                                        inbox.commit_saved_view_rename(cx);
                                    },
                                )),
                            )
                            .child(
                                compact_button(
                                    "rename-view-cancel",
                                    "Cancel",
                                    ActionKind::Secondary,
                                    !busy,
                                )
                                .on_click(cx.listener(
                                    |inbox, _, _, cx| {
                                        inbox.settings_pages.renaming_view = None;
                                        inbox.settings_pages.active_field = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .into_any_element()
                    } else {
                        let view_for_rename = view.clone();
                        let pin_id = view.id.clone();
                        let pin = SidebarPin::Saved(pin_id.clone());
                        let pinned = self.sidebar.inbox.is_pin(&pin);
                        let available = self.resolve_sidebar_pin(&pin).is_some();
                        let del_id = view.id.clone();
                        let del_rev = view.revision;
                        let display_name = pin_title(
                            PinKind::SavedView,
                            index,
                            &view.name,
                            self.settings.privacy,
                        );
                        setting_row(
                            display_name,
                            Some(
                                if !available {
                                    "Unavailable"
                                } else if pinned {
                                    "Pinned in sidebar under Mail"
                                } else {
                                    "Not pinned"
                                }
                                .into(),
                            ),
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(if available || pinned {
                                    toggle_chip(
                                        SharedString::from(format!("pin-view-{index}")),
                                        if pinned { "Pinned" } else { "Pin" },
                                        pinned,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            inbox.toggle_pin(SidebarPin::Saved(pin_id.clone()), cx);
                                        },
                                    ))
                                } else {
                                    compact_button(
                                        SharedString::from(format!("pin-view-{index}")),
                                        "Unavailable",
                                        ActionKind::Secondary,
                                        false,
                                    )
                                })
                                .child(
                                    compact_button(
                                        SharedString::from(format!("rename-view-{index}")),
                                        "Rename",
                                        ActionKind::Secondary,
                                        !busy,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            inbox.settings_pages.renaming_view =
                                                Some(SavedViewRename {
                                                    id: view_for_rename.id.clone(),
                                                    revision: view_for_rename.revision,
                                                    name: view_for_rename.name.clone(),
                                                });
                                            inbox.settings_pages.active_field =
                                                Some(SettingsField::SavedViewRename);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    compact_button(
                                        SharedString::from(format!("delete-view-{index}")),
                                        "Delete",
                                        ActionKind::Secondary,
                                        !busy,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            if !inbox.settings_pages.busy {
                                                inbox.delete_saved_view(
                                                    del_id.clone(),
                                                    del_rev,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                                ),
                        )
                    }
                })
                .collect()
        };

        let auto_label_rows: Vec<AnyElement> = if let Some(snapshot) = self.snapshot.as_ref()
            && !snapshot.auto_labels.is_empty()
        {
            snapshot
                .auto_labels
                .iter()
                .enumerate()
                .map(|(index, label)| {
                    let pin = SidebarPin::AutoLabel(label.id.clone());
                    let pinned = self.sidebar.inbox.is_pin(&pin);
                    let available = self.resolve_sidebar_pin(&pin).is_some();
                    let display_name = pin_title(
                        PinKind::AutoLabel,
                        index,
                        &label.name,
                        self.settings.privacy,
                    );
                    setting_row(
                        display_name,
                        Some(
                            if !available {
                                "Unavailable"
                            } else if pinned {
                                "Pinned in sidebar under Mail"
                            } else {
                                "Not pinned"
                            }
                            .into(),
                        ),
                        if available || pinned {
                            toggle_chip(
                                SharedString::from(format!("pin-auto-label-{index}")),
                                if pinned { "Pinned" } else { "Pin" },
                                pinned,
                            )
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                inbox.toggle_pin(pin.clone(), cx);
                            }))
                        } else {
                            compact_button(
                                SharedString::from(format!("pin-auto-label-{index}")),
                                "Unavailable",
                                ActionKind::Secondary,
                                false,
                            )
                        },
                    )
                })
                .collect()
        } else {
            Vec::new()
        };

        let accounts = self.rail_accounts();
        let unified_rows: Vec<AnyElement> = if accounts.is_empty() {
            vec![setting_row(
                "No connected accounts",
                Some("Connect an account to include it in the unified inbox.".into()),
                div(),
            )]
        } else {
            accounts
                .iter()
                .enumerate()
                .map(|(index, account)| {
                    let account_id = account.id.clone();
                    let included = !self.sidebar.inbox.is_account_excluded(&account.id);
                    let label = self.account_label(index, account);
                    setting_row(
                        label,
                        None,
                        switch(
                            SharedString::from(format!("unified-account-{index}")),
                            included,
                        )
                        .on_click(cx.listener(
                            move |inbox, _, _, cx| {
                                inbox.toggle_unified_inbox_account(account_id.clone(), cx);
                            },
                        )),
                    )
                })
                .collect()
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_heading("Startup"))
            .child(settings_card(startup_rows))
            .child(
                div()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .text_color(rgb(palette.muted))
                    .child("Applies the next time you open Emc² on this device. If the view is unavailable, Inbox opens instead."),
            )
            .child(section_heading("Pinned sidebar views"))
            .child(
                div()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .text_color(rgb(palette.muted))
                    .child("Pin saved views and Auto Labels under Mail."),
            )
            .child(settings_card(view_rows))
            .when(!auto_label_rows.is_empty(), |section| {
                section.child(settings_card(auto_label_rows))
            })
            .child(section_heading("Unified inbox"))
            .child(
                div()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .text_color(rgb(palette.muted))
                    .child("Choose which accounts appear in Inbox when All accounts is selected. You can still open each account on its own."),
            )
            .child(settings_card(unified_rows))
    }
}
