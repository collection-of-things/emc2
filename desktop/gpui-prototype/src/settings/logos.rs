use gpui::{Context, Div, SharedString, div, prelude::*};

use crate::Inbox;

use super::{ActionKind, compact_button, setting_row, settings_card};

impl Inbox {
    fn sync_sender_logos(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.sync_logos(&csrf) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(summary) => {
                        inbox.settings_pages.status = Some(format!(
                            "Checked {} domains: {} found, {} missing{}.",
                            summary.total,
                            summary.found,
                            summary.missing,
                            if summary.failed > 0 {
                                format!(", {} failed", summary.failed)
                            } else {
                                String::new()
                            }
                        ));
                        inbox.settings_pages.logo_sync = Some(summary);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }


    pub(crate) fn branding_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.settings_pages.busy;
        let detail = if let Some(summary) = &self.settings_pages.logo_sync {
            format!(
                "Last sync checked {} domains ({} logos cached, {} missing).",
                summary.total, summary.found, summary.missing
            )
        } else {
            "Fetch and cache company logos for sender domains in your inbox.".to_owned()
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(settings_card(vec![setting_row(
                "Sender logo cache",
                Some(SharedString::from(detail)),
                compact_button(
                    "settings-sync-logos",
                    if busy { "Syncing…" } else { "Sync logos" }, ActionKind::Secondary,
                    !busy,
                )
                .on_click(cx.listener(|inbox, _, _, cx| {
                    if !inbox.settings_pages.busy {
                        inbox.sync_sender_logos(cx);
                    }
                })),
            )]))
    }

}
