use emc2_gpui_prototype::sidebar_layout::NotificationScope;
use gpui::{Context, Div, div, prelude::*};

use crate::Inbox;

use super::{segment_tab, segmented_group, setting_row, settings_card, switch};

impl Inbox {
    pub(crate) fn notifications_section(&self, cx: &mut Context<Self>) -> Div {
        let prefs = self.sidebar.notifications;
        div().flex().flex_col().gap_3().child(settings_card(vec![
            setting_row(
                "Desktop notifications",
                Some(
                    "Preferences are saved locally; native GPUI alert delivery is not wired up yet."
                        .into(),
                ),
                switch("settings-notif-enabled", prefs.enabled).on_click(cx.listener(
                    |inbox, _, _, cx| {
                        inbox.sidebar.notifications.enabled ^= true;
                        inbox.save_sidebar();
                        cx.notify();
                    },
                )),
            ),
            setting_row(
                "Alert scope",
                Some("Choose which incoming messages trigger notifications.".into()),
                segmented_group([
                    segment_tab(
                        "notif-scope-important",
                        "Important",
                        None,
                        prefs.scope == NotificationScope::Important,
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| {
                        inbox.sidebar.notifications.scope = NotificationScope::Important;
                        inbox.save_sidebar();
                        cx.notify();
                    })),
                    segment_tab(
                        "notif-scope-all",
                        "All mail",
                        None,
                        prefs.scope == NotificationScope::All,
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| {
                        inbox.sidebar.notifications.scope = NotificationScope::All;
                        inbox.save_sidebar();
                        cx.notify();
                    })),
                ]),
            ),
            setting_row(
                "Show sender and subject",
                Some("Turn off to hide message details on lock screens and banners.".into()),
                switch("settings-notif-preview", prefs.show_preview).on_click(cx.listener(
                    |inbox, _, _, cx| {
                        inbox.sidebar.notifications.show_preview ^= true;
                        inbox.save_sidebar();
                        cx.notify();
                    },
                )),
            ),
        ]))
    }

}
