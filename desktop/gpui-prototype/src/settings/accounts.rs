use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px, rgb};

use crate::{
    AccountProviderPreset, Inbox, sender_visual, theme,
    ui::{disclosure_body, disclosure_header},
};

use super::{
    ActionKind, SettingsField, compact_button, section_heading, setting_row, settings_card,
    status_pill,
};

impl Inbox {
    fn save_account_rename(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.busy {
            return;
        }
        let Some(csrf) = self.csrf() else { return };
        let Some((account_id, raw_name)) = self.settings_pages.renaming_account.clone() else {
            return;
        };
        let name = raw_name.trim().to_owned();
        if name.is_empty() {
            self.settings_pages.error = Some("Enter a display name for this account.".to_owned());
            cx.notify();
            return;
        }
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.rename_account(&csrf, &account_id, &name) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.renaming_account = None;
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status = Some("Account renamed.".to_owned());
                        inbox.refresh(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reconnect_account(&mut self, account_id: String, cx: &mut Context<Self>) {
        if self.settings_pages.busy {
            return;
        }
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.reconnect_account(&csrf, &account_id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.status =
                            Some("Reconnection started. Syncing account…".to_owned());
                        inbox.refresh(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn disconnect_account(&mut self, account_id: String, cx: &mut Context<Self>) {
        if self.settings_pages.busy {
            return;
        }
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let removed_id = account_id.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.remove_account(&csrf, &account_id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.confirming_disconnect = None;
                        if inbox.account_filter.as_deref() == Some(removed_id.as_str()) {
                            inbox.account_filter = None;
                        }
                        inbox.settings_pages.status = Some("Account disconnected.".to_owned());
                        inbox.refresh(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn accounts_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let accounts = self.rail_accounts();
        let busy = self.settings_pages.busy;
        let google_configured = self.snapshot.as_ref().is_some_and(|s| s.google_configured);

        let mut connected_rows: Vec<AnyElement> = Vec::new();
        if accounts.is_empty() {
            connected_rows.push(setting_row(
                "No connected accounts",
                Some("Choose a provider below to connect your first mailbox.".into()),
                div(),
            ));
        } else {
            for (index, account) in accounts.iter().enumerate() {
                let account_id = account.id.clone();
                let label = self.account_label(index, account);
                let has_error = account.error.is_some();
                let status_text: SharedString = account
                    .error
                    .as_ref()
                    .map(|_| "Sync failed".to_owned())
                    .or_else(|| account.sync_status.clone())
                    .unwrap_or_else(|| "Connected".to_owned())
                    .into();
                let subtitle = if !self.settings.privacy
                    && account.name.as_deref().is_some_and(|n| !n.is_empty() && n != account.email)
                {
                    format!("{} · {}", account.email, status_text)
                } else {
                    status_text.to_string()
                };
                let rename_id = account_id.clone();
                let rename_seed = account.name.clone().unwrap_or_else(|| account.email.clone());
                let retry_id = account_id.clone();
                let disconnect_id = account_id.clone();
                let is_renaming = self
                    .settings_pages
                    .renaming_account
                    .as_ref()
                    .is_some_and(|(id, _)| id == &account_id);
                let is_confirming = self
                    .settings_pages
                    .confirming_disconnect
                    .as_deref()
                    == Some(account_id.as_str());

                connected_rows.push(
                    div()
                        .w_full()
                        .min_h(px(56.))
                        .px_4()
                        .py_2p5()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .size(px(28.))
                                .flex_none()
                                .rounded(px(theme::CONTROL_RADIUS))
                                .bg(rgb(palette.soft))
                                .border_1()
                                .border_color(rgb(palette.rule))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(sender_visual::provider(account, self.settings.privacy)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(theme::LABEL_SIZE))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(palette.ink))
                                                .truncate()
                                                .child(label),
                                        )
                                        .child(status_pill(status_text, !has_error)),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme::PREVIEW_SIZE))
                                        .text_color(rgb(palette.muted))
                                        .truncate()
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    compact_button(
                                        SharedString::from(format!("account-rename-{index}")),
                                        "Rename",
                                        ActionKind::Secondary,
                                        !busy,
                                    )
                                    .on_click(cx.listener(move |inbox, _, _, cx| {
                                        if inbox
                                            .settings_pages
                                            .renaming_account
                                            .as_ref()
                                            .is_some_and(|(id, _)| id == &rename_id)
                                        {
                                            inbox.settings_pages.renaming_account = None;
                                            inbox.settings_pages.active_field = None;
                                        } else {
                                            inbox.settings_pages.confirming_disconnect = None;
                                            let initial = if inbox.settings.privacy {
                                                String::new()
                                            } else {
                                                rename_seed.clone()
                                            };
                                            inbox.settings_pages.renaming_account =
                                                Some((rename_id.clone(), initial));
                                            inbox.settings_pages.active_field =
                                                Some(SettingsField::AccountRename);
                                        }
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_button(
                                        SharedString::from(format!("account-retry-{index}")),
                                        "Retry",
                                        ActionKind::Secondary,
                                        !busy,
                                    )
                                    .on_click(cx.listener(move |inbox, _, _, cx| {
                                        inbox.reconnect_account(retry_id.clone(), cx);
                                    })),
                                )
                                .child(
                                    compact_button(
                                        SharedString::from(format!("account-disconnect-{index}")),
                                        "Disconnect",
                                        ActionKind::Ghost,
                                        !busy,
                                    )
                                    .text_color(rgb(palette.danger))
                                    .on_click(cx.listener(move |inbox, _, _, cx| {
                                        if inbox
                                            .settings_pages
                                            .confirming_disconnect
                                            .as_deref()
                                            == Some(disconnect_id.as_str())
                                        {
                                            inbox.settings_pages.confirming_disconnect = None;
                                        } else {
                                            inbox.settings_pages.renaming_account = None;
                                            inbox.settings_pages.confirming_disconnect =
                                                Some(disconnect_id.clone());
                                        }
                                        cx.notify();
                                    })),
                                ),
                        )
                        .into_any_element(),
                );

                if is_renaming
                    && let Some((_, draft)) = &self.settings_pages.renaming_account
                {
                    connected_rows.push(disclosure_body(
                        SharedString::from(format!("account-rename-panel-{index}")),
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(self.settings_text_box(
                                "account-rename-input",
                                SettingsField::AccountRename,
                                draft,
                                "Account display name",
                                false,
                                false,
                                cx,
                            )))
                            .child(
                                compact_button("account-rename-save", "Save", ActionKind::Primary, !busy)
                                    .on_click(cx.listener(|inbox, _, _, cx| {
                                        inbox.save_account_rename(cx);
                                    })),
                            )
                            .child(
                                compact_button("account-rename-cancel", "Cancel", ActionKind::Ghost, !busy)
                                    .on_click(cx.listener(|inbox, _, _, cx| {
                                        inbox.settings_pages.renaming_account = None;
                                        inbox.settings_pages.active_field = None;
                                        cx.notify();
                                    })),
                            ),
                    ));
                }

                if is_confirming {
                    let confirm_id = account_id.clone();
                    connected_rows.push(disclosure_body(
                        SharedString::from(format!("account-disconnect-panel-{index}")),
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(theme::PREVIEW_SIZE))
                                    .text_color(rgb(palette.ink))
                                    .child(
                                        "Remove this account from Emc²? Local cache, drafts and queued sends will be permanently deleted; mail on the server stays untouched.",
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        compact_button(
                                            "account-disconnect-cancel",
                                            "Cancel",
                                            ActionKind::Secondary,
                                            !busy,
                                        )
                                        .on_click(cx.listener(|inbox, _, _, cx| {
                                            inbox.settings_pages.confirming_disconnect = None;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        compact_button(
                                            "account-disconnect-confirm",
                                            "Disconnect",
                                            ActionKind::Primary,
                                            !busy,
                                        )
                                        .bg(rgb(palette.danger))
                                        .on_click(cx.listener(move |inbox, _, _, cx| {
                                            inbox.disconnect_account(confirm_id.clone(), cx);
                                        })),
                                    ),
                            ),
                    ));
                }
            }
        }

        let mut provider_rows: Vec<AnyElement> = Vec::new();
        for provider in AccountProviderPreset::ALL {
            let open = self
                .setup
                .as_ref()
                .is_some_and(|form| form.provider == provider);
            let hint: SharedString = if open {
                "Hide".into()
            } else if provider == AccountProviderPreset::Gmail && !google_configured {
                "Use app password".into()
            } else {
                "Connect".into()
            };
            provider_rows.push(
                disclosure_header(
                    provider.id(),
                    SharedString::from(format!("{}-chevron", provider.id())),
                    provider.label(),
                    Some(provider.detail().into()),
                    Some(hint),
                    open,
                )
                .on_click(cx.listener(move |inbox, _, window, cx| {
                    inbox.toggle_account_provider(provider, window, cx);
                }))
                .into_any_element(),
            );
            if open {
                provider_rows.push(disclosure_body(
                    SharedString::from(format!("{}-form", provider.id())),
                    self.inline_account_form(provider == AccountProviderPreset::Gmail, cx),
                ));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_heading("Connected"))
            .child(settings_card(connected_rows))
            .child(section_heading("Connect account"))
            .child(settings_card(provider_rows))
    }
}
