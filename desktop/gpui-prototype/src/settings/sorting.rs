use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px, rgb};

use crate::{Inbox, theme};

use super::{
    ActionKind, RULE_OTHER_TABS, RuleDraft, SettingsField, compact_button, section_heading,
    segment_tab, segmented_group, setting_row, settings_card, switch, toggle_chip,
};

impl Inbox {
    fn save_new_rule(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let accounts = self.rail_accounts();
        let account_id = self
            .settings_pages
            .rule_draft
            .account_id
            .clone()
            .filter(|id| accounts.iter().any(|a| &a.id == id))
            .or_else(|| self.account_filter.clone())
            .or_else(|| (accounts.len() == 1).then(|| accounts[0].id.clone()));
        let Some(account_id) = account_id else {
            self.settings_pages.error = Some(if accounts.is_empty() {
                "Connect an account before creating a sorting rule.".to_owned()
            } else {
                "Choose which account this sorting rule applies to.".to_owned()
            });
            cx.notify();
            return;
        };
        let draft = self.settings_pages.rule_draft.clone();
        let sender = draft.sender.trim().to_owned();
        let instruction = draft.instruction.trim().to_owned();
        if sender.is_empty() || instruction.is_empty() {
            self.settings_pages.error =
                Some("Enter both a sender email address and an instruction.".to_owned());
            cx.notify();
            return;
        }
        let category = if draft.important {
            "important"
        } else {
            "other"
        };
        let tab = if draft.important {
            Some("primary")
        } else {
            Some(draft.tab)
        };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.save_rule(
                &csrf,
                &account_id,
                &sender,
                &instruction,
                category,
                tab,
                draft.relevance,
                draft.apply_existing,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.rule_draft = RuleDraft::default();
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status = Some("Sorting rule saved.".to_owned());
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

    fn delete_rule(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let delete_id = id.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_rule(&csrf, &delete_id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        if let Some(snapshot) = &mut inbox.snapshot {
                            snapshot.rules.retain(|rule| rule.id != id);
                        }
                        inbox.settings_pages.status = Some("Sorting rule deleted.".to_owned());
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


    pub(crate) fn sorting_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let rules = self
            .snapshot
            .as_ref()
            .map_or(&[][..], |s| s.rules.as_slice());
        let busy = self.settings_pages.busy;
        let draft = &self.settings_pages.rule_draft;

        let rule_rows: Vec<AnyElement> = if rules.is_empty() {
            vec![setting_row(
                "No sorting rules yet",
                Some("Add a sender rule below to teach Emc² how to classify future mail.".into()),
                div(),
            )]
        } else {
            rules
                .iter()
                .enumerate()
                .map(|(index, rule)| {
                    let del_id = rule.id.clone();
                    let target = rule
                        .tab
                        .as_deref()
                        .unwrap_or(if rule.category == "important" {
                            "primary"
                        } else {
                            "other"
                        });
                    let (title, detail) = if self.settings.privacy {
                        (
                            format!("Sender rule {}", index + 1),
                            format!("{target} · P{}", rule.relevance),
                        )
                    } else {
                        (
                            rule.sender.clone(),
                            format!("{} · {} · P{}", rule.instruction, target, rule.relevance),
                        )
                    };
                    setting_row(
                        title,
                        Some(SharedString::from(detail)),
                        compact_button(
                            SharedString::from(format!("delete-rule-{index}")),
                            "Delete", ActionKind::Secondary,
                            !busy,
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.delete_rule(del_id.clone(), cx);
                            }
                        })),
                    )
                })
                .collect()
        };

        let accounts = self.rail_accounts();
        let selected_rule_account = self
            .settings_pages
            .rule_draft
            .account_id
            .clone()
            .or_else(|| self.account_filter.clone())
            .or_else(|| (accounts.len() == 1).then(|| accounts[0].id.clone()));
        let add_card = settings_card(vec![
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_3()
                .when(accounts.len() > 1, |form| {
                    form.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(theme::PREVIEW_SIZE))
                                    .text_color(rgb(palette.muted))
                                    .child("Account"),
                            )
                            .child(div().flex().flex_wrap().gap_1p5().children(
                                accounts.iter().enumerate().map(|(index, account)| {
                                    let account_id = account.id.clone();
                                    let active = selected_rule_account.as_deref()
                                        == Some(account.id.as_str());
                                    let label = self.account_label(index, account);
                                    toggle_chip(
                                        SharedString::from(format!("rule-account-{index}")),
                                        label,
                                        active,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            inbox.settings_pages.rule_draft.account_id =
                                                Some(account_id.clone());
                                            cx.notify();
                                        },
                                    ))
                                }),
                            )),
                    )
                })
                .child(self.settings_text_box(
                    "rule-sender-input",
                    SettingsField::RuleSender,
                    &draft.sender,
                    "Sender email (e.g. billing@example.com)",
                    false,
                    false,
                    cx,
                ))
                .child(self.settings_text_box(
                    "rule-instruction-input",
                    SettingsField::RuleInstruction,
                    &draft.instruction,
                    "Reason or sorting instruction",
                    false,
                    false,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(segmented_group([
                            segment_tab("rule-cat-important", "Important", None, draft.important)
                                .on_click(cx.listener(|inbox, _, _, cx| {
                                    inbox.settings_pages.rule_draft.important = true;
                                    cx.notify();
                                })),
                            segment_tab("rule-cat-other", "Other", None, !draft.important)
                                .on_click(cx.listener(|inbox, _, _, cx| {
                                    inbox.settings_pages.rule_draft.important = false;
                                    cx.notify();
                                })),
                        ]))
                        .child(segmented_group(
                            [(1u8, "Low"), (2, "Medium"), (3, "High")].into_iter().map(
                                |(level, label)| {
                                    let id = match level {
                                        1 => "rule-rel-1",
                                        2 => "rule-rel-2",
                                        _ => "rule-rel-3",
                                    };
                                    segment_tab(id, label, None, draft.relevance == level)
                                        .on_click(cx.listener(move |inbox, _, _, cx| {
                                            inbox.settings_pages.rule_draft.relevance = level;
                                            cx.notify();
                                        }))
                                },
                            ),
                        )),
                )
                .when(!draft.important, |form| {
                    form.child(div().flex().flex_wrap().gap_2().children(
                        RULE_OTHER_TABS.into_iter().map(|(id, label)| {
                            toggle_chip(
                                SharedString::from(format!("rule-tab-{id}")),
                                label,
                                draft.tab == id,
                            )
                            .on_click(cx.listener(
                                move |inbox, _, _, cx| {
                                    inbox.settings_pages.rule_draft.tab = id;
                                    cx.notify();
                                },
                            ))
                        }),
                    ))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    switch("rule-apply-existing", draft.apply_existing).on_click(
                                        cx.listener(|inbox, _, _, cx| {
                                            inbox.settings_pages.rule_draft.apply_existing ^= true;
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme::PREVIEW_SIZE))
                                        .text_color(rgb(palette.muted))
                                        .child("Apply to matching existing mail"),
                                ),
                        )
                        .child(
                            compact_button("rule-save-btn", "Save rule", ActionKind::Primary, !busy).on_click(
                                cx.listener(|inbox, _, _, cx| {
                                    if !inbox.settings_pages.busy {
                                        inbox.save_new_rule(cx);
                                    }
                                }),
                            ),
                        ),
                )
                .into_any_element(),
        ]);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(settings_card(rule_rows))
            .child(section_heading("Add sender rule"))
            .child(add_card)
    }

}
