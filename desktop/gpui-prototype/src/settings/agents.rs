use gpui::{AnyElement, ClipboardItem, Context, Div, SharedString, div, prelude::*, px, rgb};

use crate::{Inbox, theme};

use super::{
    ActionKind, SettingsField, compact_button, section_heading, setting_row, settings_card, switch,
    toggle_chip,
};

impl Inbox {
    pub(super) fn fetch_mcp_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.mcp_loading {
            return;
        }
        self.settings_pages.mcp_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.mcp_settings() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.mcp_loading = false;
                match result {
                    Ok(mcp) => inbox.settings_pages.mcp = Some(mcp),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn update_mcp_settings(
        &mut self,
        enabled: Option<bool>,
        allow_sending: Option<bool>,
        regenerate_token: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.update_mcp_settings(&csrf, enabled, allow_sending, regenerate_token)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(mut mcp) => {
                        if mcp.endpoint.is_none() {
                            mcp.endpoint = inbox
                                .settings_pages
                                .mcp
                                .as_ref()
                                .and_then(|old| old.endpoint.clone());
                        }
                        inbox.settings_pages.mcp = Some(mcp);
                        inbox.settings_pages.status = Some(if regenerate_token {
                            "MCP token regenerated.".to_owned()
                        } else {
                            "MCP settings updated.".to_owned()
                        });
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn fetch_agent_grants(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.grants_loading {
            return;
        }
        self.settings_pages.grants_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.agent_grants() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.grants_loading = false;
                match result {
                    Ok(grants) => inbox.settings_pages.grants = Some(grants),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn create_agent_grant(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let name = self.settings_pages.new_agent_name.trim().to_owned();
        if name.is_empty() {
            self.settings_pages.error = Some("Enter a name for the assistant.".to_owned());
            cx.notify();
            return;
        }
        let accounts = self.rail_accounts();
        let account_ids: Vec<String> = if accounts.len() == 1 {
            vec![accounts[0].id.clone()]
        } else {
            accounts
                .iter()
                .filter(|account| self.settings_pages.new_agent_accounts.contains(&account.id))
                .map(|account| account.id.clone())
                .collect()
        };
        if account_ids.is_empty() {
            self.settings_pages.error =
                Some("Select at least one account to share with this assistant.".to_owned());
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
            .spawn(async move { api.create_agent_grant(&csrf, &name, &account_ids) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(_) => {
                        inbox.settings_pages.new_agent_name.clear();
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status = Some("Assistant access created.".to_owned());
                        inbox.fetch_agent_grants(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_agent_grant(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_agent_grant(&csrf, &id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.status = Some("Assistant removed.".to_owned());
                        inbox.fetch_agent_grants(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }


    pub(crate) fn agents_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.settings_pages.busy;
        let mcp = self.settings_pages.mcp.clone().unwrap_or_default();
        let mcp_enabled = mcp.enabled;
        let mcp_send = mcp.allow_sending;
        let endpoint = mcp
            .endpoint
            .clone()
            .unwrap_or_else(|| "Localhost MCP endpoint".to_owned());
        let token = mcp.token.clone();

        let mut mcp_rows = vec![
            setting_row(
                "Local MCP server",
                Some("Allow local AI tools to read and organize mail over loopback HTTP.".into()),
                switch("settings-mcp-enabled", mcp_enabled).on_click(cx.listener(
                    move |inbox, _, _, cx| {
                        if !inbox.settings_pages.busy {
                            inbox.update_mcp_settings(Some(!mcp_enabled), None, false, cx);
                        }
                    },
                )),
            ),
            setting_row(
                "Allow sending via MCP",
                Some("Keep off so assistants can only prepare drafts for your review.".into()),
                switch("settings-mcp-send", mcp_send).on_click(cx.listener(
                    move |inbox, _, _, cx| {
                        if !inbox.settings_pages.busy {
                            inbox.update_mcp_settings(None, Some(!mcp_send), false, cx);
                        }
                    },
                )),
            ),
            setting_row(
                "MCP endpoint",
                Some(SharedString::from(endpoint.clone())),
                compact_button("mcp-copy-endpoint", "Copy", ActionKind::Secondary, mcp.endpoint.is_some()).on_click(
                    cx.listener(move |inbox, _, _, cx| {
                        if let Some(ep) = inbox
                            .settings_pages
                            .mcp
                            .as_ref()
                            .and_then(|m| m.endpoint.clone())
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(ep));
                            inbox.settings_pages.status =
                                Some("MCP endpoint copied to clipboard.".to_owned());
                            cx.notify();
                        }
                    }),
                ),
            ),
        ];

        let token_detail = match &token {
            Some(tok) if !tok.is_empty() => format!("{}…", tok.chars().take(8).collect::<String>()),
            _ => "Not generated yet".to_owned(),
        };
        mcp_rows.push(setting_row(
            "MCP bearer token",
            Some(SharedString::from(token_detail)),
            div()
                .flex()
                .items_center()
                .gap_2()
                .when_some(token.filter(|t| !t.is_empty()), |row, tok| {
                    row.child(
                        compact_button("mcp-copy-token", "Copy", ActionKind::Secondary, true).on_click(cx.listener(
                            move |inbox, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(tok.clone()));
                                inbox.settings_pages.status =
                                    Some("MCP token copied to clipboard.".to_owned());
                                cx.notify();
                            },
                        )),
                    )
                })
                .child(
                    compact_button("mcp-regen-token", "Regenerate", ActionKind::Secondary, !busy).on_click(
                        cx.listener(|inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.update_mcp_settings(None, None, true, cx);
                            }
                        }),
                    ),
                ),
        ));

        let mut grant_rows: Vec<AnyElement> = match &self.settings_pages.grants {
            None if self.settings_pages.grants_loading => {
                vec![setting_row("Loading assistants…", None, div())]
            }
            None => vec![setting_row(
                "No assistant grants yet",
                Some("Create a scoped assistant token below.".into()),
                div(),
            )],
            Some(grants) if grants.is_empty() => vec![setting_row(
                "No assistant grants yet",
                Some("Create a scoped assistant token below.".into()),
                div(),
            )],
            Some(grants) => grants
                .iter()
                .enumerate()
                .map(|(index, grant)| {
                    let del_id = grant.id.clone();
                    let grant_token = grant.token.clone();
                    let detail = format!(
                        "{} account{} · {} tool{}",
                        grant.account_ids.len(),
                        if grant.account_ids.len() == 1 {
                            ""
                        } else {
                            "s"
                        },
                        grant.tools.len(),
                        if grant.tools.len() == 1 { "" } else { "s" },
                    );
                    setting_row(
                        grant.name.clone(),
                        Some(SharedString::from(detail)),
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(grant_token.filter(|t| !t.is_empty()), |row, tok| {
                                row.child(
                                    compact_button(
                                        SharedString::from(format!("grant-copy-{index}")),
                                        "Copy token", ActionKind::Secondary,
                                        true,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                tok.clone(),
                                            ));
                                            inbox.settings_pages.status = Some(
                                                "Assistant token copied to clipboard.".to_owned(),
                                            );
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .child(
                                compact_button(
                                    SharedString::from(format!("grant-del-{index}")),
                                    "Remove", ActionKind::Secondary,
                                    !busy,
                                )
                                .on_click(cx.listener(
                                    move |inbox, _, _, cx| {
                                        if !inbox.settings_pages.busy {
                                            inbox.delete_agent_grant(del_id.clone(), cx);
                                        }
                                    },
                                )),
                            ),
                    )
                })
                .collect(),
        };

        let accounts = self.rail_accounts();
        grant_rows.push(
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2p5()
                .when(accounts.len() > 1, |box_| {
                    box_.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(theme::PREVIEW_SIZE))
                                    .text_color(rgb(theme::palette().muted))
                                    .child("Accounts this assistant can read"),
                            )
                            .child(div().flex().flex_wrap().gap_1p5().children(
                                accounts.iter().enumerate().map(|(index, account)| {
                                    let account_id = account.id.clone();
                                    let active = self
                                        .settings_pages
                                        .new_agent_accounts
                                        .contains(&account.id);
                                    let label = self.account_label(index, account);
                                    toggle_chip(
                                        SharedString::from(format!("agent-account-{index}")),
                                        label,
                                        active,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            if !inbox
                                                .settings_pages
                                                .new_agent_accounts
                                                .remove(&account_id)
                                            {
                                                inbox
                                                    .settings_pages
                                                    .new_agent_accounts
                                                    .insert(account_id.clone());
                                            }
                                            cx.notify();
                                        },
                                    ))
                                }),
                            )),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(self.settings_text_box(
                            "new-agent-name-input",
                            SettingsField::AgentName,
                            &self.settings_pages.new_agent_name,
                            "New assistant name…",
                            false,
                            false,
                            cx,
                        )))
                        .child(
                            compact_button("create-agent-btn", "Add assistant", ActionKind::Primary, !busy)
                                .on_click(cx.listener(|inbox, _, _, cx| {
                                    if !inbox.settings_pages.busy {
                                        inbox.create_agent_grant(cx);
                                    }
                                })),
                        ),
                )
                .into_any_element(),
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_heading("Local MCP"))
            .child(settings_card(mcp_rows))
            .child(section_heading("Assistant access"))
            .child(settings_card(grant_rows))
    }

}
