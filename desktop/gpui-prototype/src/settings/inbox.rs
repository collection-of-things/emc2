use emc2_gpui_prototype::mail::InboxAutopilot;
use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px, rgb};

use crate::{Inbox, theme};

use super::{
    AUTOPILOT_TABS, ActionKind, SavedViewRename, SettingsField, compact_button, section_heading,
    setting_row, settings_card, switch, toggle_chip,
};

impl Inbox {
    fn save_inbox_autopilot(&mut self, next: InboxAutopilot, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.save_inbox_autopilot(&csrf, &next) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(saved) => {
                        if let Some(snapshot) = &mut inbox.snapshot {
                            snapshot.inbox_autopilot = saved;
                        }
                        inbox.settings_pages.status =
                            Some("Inbox Autopilot settings saved.".to_owned());
                    }
                    Err(err) => {
                        inbox.settings_pages.error = Some(err.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn fetch_saved_views(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.saved_views_loading {
            return;
        }
        self.settings_pages.saved_views_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.saved_views() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.saved_views_loading = false;
                match result {
                    Ok(views) => inbox.settings_pages.saved_views = Some(views),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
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
                        inbox.fetch_saved_views(cx);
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
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_saved_view(&csrf, &id, revision) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.status = Some("Saved view deleted.".to_owned());
                        inbox.fetch_saved_views(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }


    pub(crate) fn inbox_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let autopilot = self
            .snapshot
            .as_ref()
            .map(|s| s.inbox_autopilot.clone())
            .unwrap_or_default();
        let busy = self.settings_pages.busy;

        let toggle_next = {
            let mut next = autopilot.clone();
            next.enabled = !autopilot.enabled;
            if next.enabled && next.tabs.is_empty() {
                next.tabs = vec!["promotions".to_owned(), "newsletters".to_owned()];
            }
            next
        };

        let autopilot_card =
            settings_card(vec![
                setting_row(
                    "Inbox Autopilot",
                    Some(
                        "Automatically archive low-value categories once they have been sorted."
                            .into(),
                    ),
                    switch("settings-autopilot", autopilot.enabled).on_click(cx.listener(
                        move |inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.save_inbox_autopilot(toggle_next.clone(), cx);
                            }
                        },
                    )),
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
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child("Categories handled by Autopilot"),
                    )
                    .child(div().flex().flex_wrap().gap_2().children(
                        AUTOPILOT_TABS.into_iter().map(|(id, label)| {
                            let selected = autopilot.tabs.iter().any(|t| t == id);
                            let mut next = autopilot.clone();
                            if selected {
                                next.tabs.retain(|t| t != id);
                                if next.tabs.is_empty() {
                                    next.enabled = false;
                                }
                            } else {
                                next.tabs.push(id.to_owned());
                            }
                            toggle_chip(
                                SharedString::from(format!("autopilot-tab-{id}")),
                                label,
                                selected,
                            )
                            .on_click(cx.listener(
                                move |inbox, _, _, cx| {
                                    if !inbox.settings_pages.busy {
                                        inbox.save_inbox_autopilot(next.clone(), cx);
                                    }
                                },
                            ))
                        }),
                    ))
                    .into_any_element(),
            ]);

        let view_rows: Vec<AnyElement> = match &self.settings_pages.saved_views {
            None if self.settings_pages.saved_views_loading => {
                vec![setting_row("Loading saved views…", None, div())]
            }
            None => vec![setting_row(
                "No saved views yet",
                Some("Save a filtered search from the command bar to pin it here.".into()),
                div(),
            )],
            Some(views) if views.is_empty() => vec![setting_row(
                "No saved views yet",
                Some("Save a filtered search from the command bar to pin it here.".into()),
                div(),
            )],
            Some(views) => views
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
                                compact_button("rename-view-save", "Save", ActionKind::Primary, !busy).on_click(
                                    cx.listener(|inbox, _, _, cx| {
                                        inbox.commit_saved_view_rename(cx);
                                    }),
                                ),
                            )
                            .child(
                                compact_button("rename-view-cancel", "Cancel", ActionKind::Secondary, !busy)
                                    .on_click(cx.listener(|inbox, _, _, cx| {
                                        inbox.settings_pages.renaming_view = None;
                                        inbox.settings_pages.active_field = None;
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                    } else {
                        let view_for_rename = view.clone();
                        let del_id = view.id.clone();
                        let del_rev = view.revision;
                        setting_row(
                            view.name.clone(),
                            None,
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    compact_button(
                                        SharedString::from(format!("rename-view-{index}")),
                                        "Rename", ActionKind::Secondary,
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
                                        "Delete", ActionKind::Secondary,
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
                .collect(),
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(autopilot_card)
            .child(section_heading("Saved views"))
            .child(settings_card(view_rows))
    }

}
