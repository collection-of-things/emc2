//! In-app notices: new mail, confirmed actions and failures, one card each.

use std::{
    collections::VecDeque,
    future::poll_fn,
    sync::{Arc, Mutex},
    task::{Poll, Waker},
    time::{Duration, Instant},
};

use emc2_gpui_prototype::{
    desktop_notice::DesktopNotices,
    mail::MailAction,
    mail_date, notice_sound,
    notices::{ArrivalCursor, NoticeMail, desktop_notices, notice_lines},
    sidebar_layout::NoticePosition,
};
use gpui::{
    AnyElement, Context, Div, FontWeight, Stateful, Task, Window, div, prelude::*, px, rgb,
};

use crate::{
    Inbox, motion::{self, Inert}, now_millis, theme,
    ui::{self, ActionKind},
};

const WIDTH: f32 = 340.;
const HEIGHT: f32 = 60.;
/// The bar with "more" and "Dismiss all", around one row of controls.
const MORE_HEIGHT: f32 = theme::CONTROL_HEIGHT + 8.;
const GAP: f32 = 8.;
const EDGE: f32 = 14.;
/// Clears the window buttons when notices sit at the top.
const TOP: f32 = 56.;
/// Room the refresh error takes in the bottom right corner.
const REFRESH_ERROR: f32 = 60.;
/// Cards on screen before older ones collect behind a "more" control.
const VISIBLE: usize = 3;
/// Oldest cards are dropped past this, so an unattended window stays light.
const KEPT: usize = 30;

/// Clicked system notifications on their way from a system thread to the app.
#[derive(Default)]
struct Clicks(Mutex<(VecDeque<Option<String>>, Option<Waker>)>);

impl Clicks {
    fn push(&self, mail: Option<String>) {
        if let Ok(mut state) = self.0.lock() {
            state.0.push_back(mail);
            if let Some(waker) = state.1.take() {
                waker.wake();
            }
        }
    }

    async fn next(&self) -> Option<String> {
        poll_fn(|cx| {
            let Ok(mut state) = self.0.lock() else {
                return Poll::Pending;
            };
            match state.0.pop_front() {
                Some(mail) => Poll::Ready(mail),
                None => {
                    state.1 = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }
}

enum Content {
    Mail(NoticeMail),
    Done {
        title: String,
        detail: Option<String>,
        undo: bool,
    },
    Failed {
        title: &'static str,
        detail: String,
    },
}

struct Card {
    id: usize,
    content: Content,
    expires: Option<Instant>,
    /// False while the card is leaving.
    open: bool,
}

pub(crate) struct NoticeStack {
    cards: Vec<Card>,
    next_id: usize,
    expanded: bool,
    /// Since when the pointer rests on the stack, which pauses every timer.
    hovered: Option<Instant>,
    timer: Option<Task<()>>,
    pub(crate) arrivals: ArrivalCursor,
    pub(crate) desktop: DesktopNotices,
    clicks: Arc<Clicks>,
}

impl NoticeStack {
    pub(crate) fn new() -> Self {
        let clicks = Arc::new(Clicks::default());
        let opened = clicks.clone();
        Self {
            cards: Vec::new(),
            next_id: 0,
            expanded: false,
            hovered: None,
            timer: None,
            arrivals: ArrivalCursor::default(),
            desktop: DesktopNotices::new(Arc::new(move |mail| opened.push(mail))),
            clicks,
        }
    }

    fn push(&mut self, content: Content, lasts: Option<Duration>) {
        self.next_id += 1;
        self.cards.push(Card {
            id: self.next_id,
            content,
            expires: lasts.map(|lasts| Instant::now() + lasts),
            open: true,
        });
        if self.cards.len() > KEPT {
            self.cards.remove(0);
        }
    }

    fn close(&mut self, id: usize) {
        if let Some(card) = self.cards.iter_mut().find(|card| card.id == id) {
            card.open = false;
        }
        if self.cards.iter().all(|card| !card.open) {
            self.expanded = false;
            self.hovered = None;
        }
    }

    fn close_all(&mut self) {
        for id in self.cards.iter().map(|card| card.id).collect::<Vec<_>>() {
            self.close(id);
        }
    }

    /// Closes what ran out of time and says how long until the next one does.
    fn expire(&mut self, now: Instant) -> Option<Duration> {
        if self.hovered.is_some() {
            return None;
        }
        let expired: Vec<_> = self
            .cards
            .iter()
            .filter(|card| card.open && card.expires.is_some_and(|at| at <= now))
            .map(|card| card.id)
            .collect();
        for id in expired {
            self.close(id);
        }
        self.cards
            .iter()
            .filter(|card| card.open)
            .filter_map(|card| card.expires)
            .min()
            .map(|at| at.saturating_duration_since(now))
    }

    /// Reading a card must not race its timer, so hovering stops the clock.
    fn hover(&mut self, over: bool, now: Instant) {
        if over {
            self.hovered.get_or_insert(now);
        } else if let Some(since) = self.hovered.take() {
            for card in &mut self.cards {
                if let Some(expires) = &mut card.expires {
                    *expires += now.saturating_duration_since(since);
                }
            }
        }
    }

    /// The newest cards, every failure, and how many others wait behind them.
    fn shown(&self) -> (Vec<usize>, usize) {
        let open: Vec<_> = self.cards.iter().filter(|card| card.open).collect();
        let hidden_before = open.len().saturating_sub(VISIBLE);
        let shown: Vec<_> = open
            .iter()
            .enumerate()
            .filter(|(index, card)| {
                self.expanded
                    || *index >= hidden_before
                    || matches!(card.content, Content::Failed { .. })
            })
            .map(|(_, card)| card.id)
            .collect();
        let hidden = open.len() - shown.len();
        (shown, hidden)
    }
}

/// What a confirmed action is called, for the ones that move mail out of view.
pub(crate) fn confirmation(action: MailAction) -> Option<String> {
    match action {
        MailAction::Archive => Some("Archived".into()),
        MailAction::Inbox => Some("Moved to Inbox".into()),
        MailAction::Unsnooze => Some("Returned to Inbox".into()),
        MailAction::Trash => Some("Moved to Trash".into()),
        MailAction::Snooze { until } => {
            let (day, today) = (mail_date::day(until), mail_date::day(now_millis()));
            let clock = mail_date::clock(until);
            Some(if day == today {
                format!("Snoozed until {clock}")
            } else if today.next_day() == Some(day) {
                format!("Snoozed until tomorrow, {clock}")
            } else {
                format!("Snoozed until {}, {clock}", mail_date::month_day(day))
            })
        }
        MailAction::Read | MailAction::Unread | MailAction::Pin | MailAction::Unpin => None,
    }
}

impl Inbox {
    /// Opens the mail behind every system notification the user clicks.
    pub(crate) fn watch_notice_clicks(&self, window: &Window, cx: &mut Context<Self>) {
        let clicks = self.notices.clicks.clone();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let mail = clicks.next().await;
                let opened = this.update_in(cx, |inbox, window, cx| {
                    window.activate_window();
                    if let Some(id) = mail {
                        inbox.open_notice(&id, window, cx);
                    }
                });
                if opened.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Announces new mail in the app, on the desktop and with one sound.
    pub(crate) fn announce_mail(&mut self, mail: Vec<NoticeMail>, cx: &mut Context<Self>) {
        let prefs = self.sidebar.notifications;
        if mail.is_empty() || !(prefs.new_mail || prefs.desktop) {
            return;
        }
        // One place is enough: with the app in front, its own notice is seen.
        let desktop = prefs.desktop && !(self.window_active && prefs.new_mail);
        self.deliver(mail, desktop, cx);
    }

    /// Shows sample mail through every enabled channel.
    pub(crate) fn preview_notice(&mut self, cx: &mut Context<Self>) {
        let prefs = self.sidebar.notifications;
        if prefs.new_mail || prefs.desktop {
            self.deliver(vec![NoticeMail::sample()], prefs.desktop, cx);
        }
    }

    fn deliver(&mut self, mail: Vec<NoticeMail>, desktop: bool, cx: &mut Context<Self>) {
        let prefs = self.sidebar.notifications;
        if desktop {
            for notice in desktop_notices(&prefs, self.settings.privacy, &mail) {
                self.notices.desktop.show(notice);
            }
        }
        notice_sound::play(&prefs, self.preference.as_deref(), desktop);
        if prefs.new_mail {
            for mail in mail {
                self.push_notice(Content::Mail(mail), cx);
            }
        }
    }

    /// Tells the user an action went through. What moved mail out of view gets
    /// a notice; anything else, or everything with notices off, stays quiet.
    pub(crate) fn confirm_action(
        &mut self,
        action: MailAction,
        detail: Option<String>,
        undo: bool,
        cx: &mut Context<Self>,
    ) {
        let title = confirmation(action).filter(|_| self.sidebar.notifications.confirmations);
        let Some(title) = title else {
            if undo {
                self.drop_confirmation();
            }
            self.status = Some("Mail action saved.".into());
            return;
        };
        self.status = None;
        let content = Content::Done {
            title,
            detail,
            undo,
        };
        let lasts = self.notice_duration();
        // Only the last action can be undone, so its card takes the place of
        // the one before it instead of stacking up.
        if let Some(card) = self.notices.cards.last_mut()
            && card.open
            && matches!(card.content, Content::Done { .. })
        {
            card.content = content;
            card.expires = lasts.map(|lasts| Instant::now() + lasts);
            self.schedule_notices(cx);
        } else {
            self.drop_confirmation();
            self.push_notice(content, cx);
        }
    }

    /// Reports a failure. It stays until dismissed, whatever the preferences.
    pub(crate) fn failure_notice(
        &mut self,
        title: &'static str,
        detail: String,
        cx: &mut Context<Self>,
    ) {
        let shown = self.notices.cards.iter().any(|card| {
            card.open
                && matches!(&card.content, Content::Failed { title: t, detail: d }
                    if *t == title && *d == detail)
        });
        if !shown {
            self.push_notice(Content::Failed { title, detail }, cx);
        }
    }

    /// Hides the confirmation whose undo was just used or replaced.
    pub(crate) fn drop_confirmation(&mut self) {
        let done: Vec<_> = self
            .notices
            .cards
            .iter()
            .filter(|card| matches!(card.content, Content::Done { .. }))
            .map(|card| card.id)
            .collect();
        for id in done {
            self.notices.close(id);
        }
    }

    fn notice_duration(&self) -> Option<Duration> {
        let millis = self.sidebar.notifications.duration.millis();
        (millis > 0).then(|| Duration::from_millis(millis.into()))
    }

    fn push_notice(&mut self, content: Content, cx: &mut Context<Self>) {
        let lasts = match content {
            Content::Failed { .. } => None,
            _ => self.notice_duration(),
        };
        self.notices.push(content, lasts);
        self.schedule_notices(cx);
    }

    fn schedule_notices(&mut self, cx: &mut Context<Self>) {
        self.notices.timer = self.notices.expire(Instant::now()).map(|wait| {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                executor.timer(wait).await;
                this.update(cx, |inbox, cx| inbox.schedule_notices(cx)).ok();
            })
        });
        cx.notify();
    }

    fn open_notice(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_page.take().is_some() {
            self.close_theme_dialog(cx);
        }
        self.drafts_page = false;
        self.show_pending_unavailable_notice(cx);
        self.open_source_mail_by_id(id, cx);
        if self.composer.is_none() && self.setup.is_none() {
            self.focus.focus(window);
        }
    }

    fn notice_card(&self, card: &Card, t: f32, cx: &mut Context<Self>) -> AnyElement {
        let palette = theme::palette();
        let id = card.id;
        let (icon, tint, title, detail, action) = match &card.content {
            Content::Mail(mail) => {
                let prefs = self.sidebar.notifications;
                let (title, detail) = notice_lines(&prefs, self.settings.privacy, mail);
                let open = prefs.open_mail && !mail.id.is_empty();
                (
                    "inbox",
                    palette.accent,
                    title,
                    detail,
                    open.then_some("Open"),
                )
            }
            Content::Done {
                title,
                detail,
                undo,
            } => (
                "check",
                palette.accent,
                title.clone(),
                detail.clone().filter(|_| !self.settings.privacy),
                (*undo && self.undo.is_some()).then_some("Undo"),
            ),
            Content::Failed { title, detail } => (
                "info",
                palette.danger,
                (*title).to_owned(),
                Some(detail.clone()),
                None,
            ),
        };
        let wraps = matches!(card.content, Content::Failed { .. });
        let surface = div()
            .id(("notice", id))
            .w_full()
            .when(!wraps, |surface| surface.h(px(HEIGHT)))
            .when(wraps, |surface| surface.min_h(px(HEIGHT)))
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_2p5()
            .map(theme::outline)
            .map(theme::menu_shadow)
            .rounded(px(theme::card_radius()))
            .bg(rgb(palette.raised))
            .child(
                theme::icon(icon)
                    .size(px(16.))
                    .flex_none()
                    .text_color(rgb(tint)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(theme::LABEL_SIZE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(palette.ink))
                            .truncate()
                            .child(title),
                    )
                    .when_some(detail, |text, detail| {
                        text.child(
                            div()
                                .when(!wraps, |detail| detail.truncate())
                                .text_size(px(theme::PREVIEW_SIZE))
                                .text_color(rgb(palette.muted))
                                .child(detail),
                        )
                    }),
            )
            .when_some(action, |surface, label| {
                surface.child(
                    ui::compact_button(("notice-action", id), label, ActionKind::Secondary, true)
                        .on_click(cx.listener(move |inbox, _, window, cx| {
                            inbox.act_on_notice(id, window, cx);
                        })),
                )
            })
            .child(
                ui::icon_button(("notice-close", id), "close", "Dismiss").on_click(cx.listener(
                    move |inbox, _, _, cx| {
                        inbox.notices.close(id);
                        inbox.schedule_notices(cx);
                    },
                )),
            )
            .inert(!card.open);
        // The slot opens and closes with the card, so its neighbours glide.
        div()
            .w_full()
            .flex_none()
            .opacity(t)
            .when(!wraps, |slot| slot.h(px((HEIGHT + GAP) * motion::grow(t))))
            .when(wraps, |slot| slot.pb(px(GAP)))
            .child(surface)
            .into_any_element()
    }

    fn act_on_notice(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self
            .notices
            .cards
            .iter()
            .find(|card| card.id == id && card.open)
        else {
            return;
        };
        let mail = match &card.content {
            Content::Mail(mail) => Some(mail.id.clone()),
            _ => None,
        };
        self.notices.close(id);
        match mail {
            Some(mail) => self.open_notice(&mail, window, cx),
            None => self.undo_action(cx),
        }
        self.schedule_notices(cx);
    }

    fn notice_overflow(&self, hidden: usize, t: f32, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let label = if hidden > 0 {
            format!("{hidden} more")
        } else {
            "Show fewer".to_owned()
        };
        div()
            .flex_none()
            .opacity(t)
            .h(px((MORE_HEIGHT + GAP) * motion::grow(t)))
            .flex()
            .justify_end()
            .child(
                div()
                    .h(px(MORE_HEIGHT))
                    .p_1()
                    .flex()
                    .gap_1()
                    .map(theme::outline)
                    .map(theme::menu_shadow)
                    .rounded(px(theme::card_radius()))
                    .bg(rgb(palette.raised))
                    .child(
                        ui::compact_button("notice-more", label, ActionKind::Ghost, true).on_click(
                            cx.listener(|inbox, _, _, cx| {
                                inbox.notices.expanded ^= true;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        ui::compact_button(
                            "notice-dismiss-all",
                            "Dismiss all",
                            ActionKind::Ghost,
                            true,
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.notices.close_all();
                            inbox.schedule_notices(cx);
                        })),
                    ),
            )
    }

    /// The stack over the whole window, at the position chosen in Settings.
    pub(crate) fn notice_layer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let (shown, hidden) = self.notices.shown();
        let progress: Vec<_> = self
            .notices
            .cards
            .iter()
            .map(|card| {
                (
                    card.id,
                    motion::arriving(&format!("notice:{}", card.id), shown.contains(&card.id)),
                )
            })
            .collect();
        let gone = |id: usize| progress.iter().any(|(card, t)| *card == id && t.is_none());
        self.notices
            .cards
            .retain(|card| card.open || !gone(card.id));
        let expanded = self.notices.expanded && shown.len() > VISIBLE;
        let more = motion::arriving("notice-more", hidden > 0 || expanded);
        if self.notices.cards.is_empty() && more.is_none() {
            return None;
        }

        let position = self.sidebar.notifications.position;
        let (position, right, bottom) = self.notice_corner(position, window);
        // Makes way for the composer, also when it opens under a notice.
        let right = motion::slide("notices:right", right, motion::MOVE);
        let bottom = motion::slide("notices:bottom", bottom, motion::MOVE);
        let top = position == NoticePosition::TopRight;
        let mut cards: Vec<AnyElement> = self
            .notices
            .cards
            .iter()
            .filter_map(|card| {
                let t = progress.iter().find(|(id, _)| *id == card.id)?.1?;
                Some(self.notice_card(card, t, cx))
            })
            .collect();
        if let Some(t) = more {
            cards.insert(0, self.notice_overflow(hidden, t, cx).into_any_element());
        }
        if top {
            cards.reverse();
        }
        let view = window.viewport_size();
        let width = WIDTH.min(f32::from(view.width) - 2. * EDGE);
        Some(
            div()
                .id("notices")
                .occlude()
                .absolute()
                .w(px(width))
                .map(|layer| match position {
                    NoticePosition::BottomCenter => {
                        layer.left(px((f32::from(view.width) - width) / 2.))
                    }
                    _ => layer.right(px(right)),
                })
                .map(|layer| {
                    if top {
                        layer.top(px(TOP))
                    } else {
                        layer.bottom(px(bottom - GAP))
                    }
                })
                .flex()
                .flex_col()
                .when(expanded, |layer| {
                    layer
                        .max_h(px(f32::from(view.height) * 0.6))
                        .overflow_y_scroll()
                })
                .on_hover(cx.listener(|inbox, over: &bool, _, cx| {
                    inbox.notices.hover(*over, Instant::now());
                    inbox.schedule_notices(cx);
                }))
                .children(cards),
        )
    }

    /// Keeps bottom-right notices clear of the composer and the refresh error.
    fn notice_corner(
        &self,
        position: NoticePosition,
        window: &Window,
    ) -> (NoticePosition, f32, f32) {
        if position != NoticePosition::BottomRight {
            return (position, EDGE, EDGE);
        }
        if self.composer.is_none() {
            let error = if self.refresh_error.is_some() {
                REFRESH_ERROR
            } else {
                0.
            };
            return (position, EDGE, EDGE + error);
        }
        if self.compose_minimized() {
            return (
                position,
                EDGE,
                theme::COMPOSE_MARGIN + theme::COMPOSE_MINIMIZED_HEIGHT + GAP,
            );
        }
        let expanded = f32::from(u8::from(self.compose_expanded()));
        let beside = theme::COMPOSE_MARGIN + self.composer_width(window, expanded) + EDGE;
        if beside + WIDTH + EDGE <= f32::from(window.viewport_size().width) {
            (position, beside, EDGE)
        } else {
            (NoticePosition::TopRight, EDGE, EDGE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack() -> NoticeStack {
        NoticeStack::new()
    }

    fn mail() -> Content {
        Content::Mail(NoticeMail::sample())
    }

    #[test]
    fn older_cards_wait_behind_the_newest_three_but_failures_stay() {
        let mut stack = stack();
        let failed = Content::Failed {
            title: "Undo not confirmed",
            detail: "No network".into(),
        };
        stack.push(failed, None);
        for _ in 0..5 {
            stack.push(mail(), None);
        }
        assert_eq!(stack.shown(), (vec![1, 4, 5, 6], 2));
        stack.expanded = true;
        assert_eq!(stack.shown(), (vec![1, 2, 3, 4, 5, 6], 0));
        stack.close_all();
        assert_eq!(stack.shown(), (vec![], 0));
        assert!(!stack.expanded);
    }

    #[test]
    fn hovering_pauses_the_timer_and_leaving_gives_the_time_back() {
        let mut stack = stack();
        let start = Instant::now();
        stack.push(mail(), Some(Duration::from_secs(3)));
        stack.push(mail(), None);
        assert!(stack.expire(start).is_some());
        stack.hover(true, start + Duration::from_secs(1));
        assert_eq!(stack.expire(start + Duration::from_secs(60)), None);
        assert_eq!(stack.shown().0, [1, 2]);
        stack.hover(false, start + Duration::from_secs(61));
        assert!(stack.expire(start + Duration::from_secs(62)).is_some());
        assert_eq!(stack.expire(start + Duration::from_secs(64)), None);
        assert_eq!(stack.shown().0, [2]);
    }

    #[test]
    fn only_actions_that_move_mail_are_confirmed() {
        assert_eq!(
            confirmation(MailAction::Archive).as_deref(),
            Some("Archived")
        );
        assert_eq!(confirmation(MailAction::Read), None);
        assert_eq!(confirmation(MailAction::Pin), None);
        let until = now_millis() + 5 * 86_400_000;
        let snoozed = confirmation(MailAction::Snooze { until }).unwrap();
        assert!(
            snoozed.starts_with("Snoozed until ") && snoozed.contains(", "),
            "{snoozed}"
        );
    }
}
