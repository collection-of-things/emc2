use gpui::{AnyElement, ClipboardItem, Context, Div, SharedString, div, prelude::*};

use crate::Inbox;

use super::{ActionKind, compact_button, setting_row, settings_card, status_pill, switch};

impl Inbox {
    pub(super) fn fetch_phone_access(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.phone_loading {
            return;
        }
        self.settings_pages.phone_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.phone_access() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.phone_loading = false;
                match result {
                    Ok(status) => inbox.settings_pages.phone_access = Some(status),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_phone_access(&mut self, enable: bool, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.set_phone_access(&csrf, enable) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(status) => {
                        inbox.settings_pages.phone_access = Some(status);
                        inbox.settings_pages.status = Some(if enable {
                            "Phone access enabled.".to_owned()
                        } else {
                            "Phone access disabled.".to_owned()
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


    pub(crate) fn phone_access_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.settings_pages.busy;
        let rows: Vec<AnyElement> = match &self.settings_pages.phone_access {
            None if self.settings_pages.phone_loading => {
                vec![setting_row("Checking phone access…", None, div())]
            }
            None => vec![setting_row(
                "Phone access",
                Some("Could not read phone access status from the mail service.".into()),
                compact_button("phone-retry", "Retry", ActionKind::Secondary, !busy).on_click(cx.listener(
                    |inbox, _, _, cx| {
                        inbox.fetch_phone_access(cx);
                    },
                )),
            )],
            Some(status) => {
                let enabled = status.state == "enabled";
                let label = match status.state.as_str() {
                    "enabled" => "Enabled",
                    "disabled" => "Disabled",
                    _ => "Unavailable",
                };
                let detail = status.message.clone().unwrap_or_else(|| {
                    "Phone access is available when running the browser host over Tailscale HTTPS."
                        .to_owned()
                });
                let mut items = vec![setting_row(
                    "Tailscale HTTPS access",
                    Some(SharedString::from(detail)),
                    if status.can_manage {
                        switch("settings-phone-toggle", enabled)
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                if !inbox.settings_pages.busy {
                                    inbox.set_phone_access(!enabled, cx);
                                }
                            }))
                            .into_any_element()
                    } else {
                        status_pill(label, enabled).into_any_element()
                    },
                )];
                if let Some(url) = status.url.clone().filter(|u| !u.is_empty()) {
                    items.push(setting_row(
                        "Phone URL",
                        Some(SharedString::from(url.clone())),
                        compact_button("phone-copy-url", "Copy", ActionKind::Secondary, true).on_click(cx.listener(
                            move |inbox, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                inbox.settings_pages.status =
                                    Some("Phone access URL copied to clipboard.".to_owned());
                                cx.notify();
                            },
                        )),
                    ));
                }
                items
            }
        };
        div().flex().flex_col().gap_3().child(settings_card(rows))
    }
}
