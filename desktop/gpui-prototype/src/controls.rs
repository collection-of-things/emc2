use super::*;
use emc2_gpui_prototype::mail::{MailFilters, PinEdits, Sort};
use emc2_gpui_prototype::sidebar_layout::{InboxPrefs, PinKind, pin_title};
use std::{cmp::Ordering, collections::HashSet};

const BATCH_LIMIT: usize = 200;

/// Whether a search hit belongs in the deliberately narrowed mailbox.
fn search_match_in_scope(
    matches: Option<&HashSet<(String, String)>>,
    narrow_to_mailbox: bool,
    view: MailView,
    mail: &Summary,
    now: u64,
    show_archived: bool,
) -> bool {
    matches.is_some_and(|matches| matches.contains(&(mail.account_id.clone(), mail.id.clone())))
        && (!narrow_to_mailbox || view.includes_with_archived(mail, now, show_archived))
}

/// Whether deleting `removed` affects the active destination.
pub(crate) fn affected_by_deletion(
    destination: &Destination,
    label: Option<&LabelScope>,
    removed: &SidebarPin,
) -> bool {
    match (destination, removed) {
        (Destination::Pin(current, _), _) if current == removed => true,
        (
            Destination::Pin(SidebarPin::Saved(_), _),
            SidebarPin::AutoLabel(id),
        ) => {
            matches!(label, Some(LabelScope::Auto { id: active, .. }) if active == id)
        }
        _ => false,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SearchCompletion {
    Stale,
    Apply,
    Fallback,
}

/// Settles one search response while preserving stale startup guards.
fn search_completion(
    pending: &mut Option<SidebarPin>,
    current: &Destination,
    version: u64,
    current_version: u64,
    failed: bool,
    untouched: bool,
) -> SearchCompletion {
    if version != current_version {
        return SearchCompletion::Stale;
    }
    let startup = pending.take();
    if failed
        && untouched
        && matches!(current, Destination::Pin(pin, _) if startup.as_ref() == Some(pin))
    {
        SearchCompletion::Fallback
    } else {
        SearchCompletion::Apply
    }
}

/// Formats the removable label for an unpinned saved view or Auto Label.
fn unpinned_title(pin: &SidebarPin, index: usize, name: &str, privacy: bool) -> String {
    let (kind, label) = match pin {
        SidebarPin::Saved(_) => (PinKind::SavedView, "Saved view"),
        SidebarPin::AutoLabel(_) => (PinKind::AutoLabel, "Auto Label"),
    };
    let title = pin_title(kind, index, name, privacy);
    if privacy {
        title
    } else {
        format!("{label}: {title}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountChange {
    Unchanged,
    RebuildUnderDrafts,
    ShowMail,
}

pub(super) struct Controls {
    history: DestinationHistory,
    label_scope: Option<LabelScope>,
    query: String,
    overlay_query_cleared: bool,
    search_version: u64,
    matches: Option<HashSet<(String, String)>>,
    error: Option<String>,
    filter_open: bool,
    unread: bool,
    pinned: bool,
    has_file: bool,
    show_archived: bool,
    relevance: u8,
    sort: Sort,
    checked: HashSet<(String, String)>,
    batch_trash: bool,
    more_open: bool,
}

impl Controls {
    pub fn new(initial_view: MailView) -> Self {
        Self {
            history: DestinationHistory::new(Destination::Folder(initial_view, None)),
            label_scope: None,
            query: String::new(),
            overlay_query_cleared: false,
            search_version: 0,
            matches: None,
            error: None,
            filter_open: false,
            unread: false,
            pinned: false,
            has_file: false,
            show_archived: false,
            relevance: 0,
            sort: Sort::Newest,
            checked: HashSet::new(),
            batch_trash: false,
            more_open: false,
        }
    }

    pub fn clear_checked(&mut self) {
        self.checked.clear();
    }

    pub fn is_checked(&self, mail: &Summary) -> bool {
        self.checked
            .contains(&(mail.id.clone(), mail.account_id.clone()))
    }

    pub fn toggle_checked(&mut self, identity: (String, String)) -> Result<bool, &'static str> {
        toggle_checked_set(&mut self.checked, identity)
    }

    pub fn visit(&mut self, destination: Destination) {
        if self.history.visit(destination) {
            self.checked.clear();
        }
    }

    pub fn visit_folder(&mut self, view: MailView, account: Option<String>) {
        // All cached exits the Pinned shortcut without clearing user-selected filters.
        if view == MailView::Cached && matches!(self.current_destination(), Destination::Pinned(..)) {
            self.pinned = false;
        }
        self.visit(Destination::filtered(view, account, self.filters()));
    }

    /// Visits a folder or pinned-filter route and returns the destination entered.
    pub fn visit_folder_route(
        &mut self,
        view: MailView,
        account: Option<String>,
        pinned: bool,
    ) -> Destination {
        let destination = Destination::folder(view, account, pinned);
        self.visit(destination.clone());
        destination
    }

    /// Chooses the global mail route used when a source message is outside the current rows.
    pub fn visit_source_if_missing(
        &mut self,
        row: Option<usize>,
        account: &mut Option<String>,
    ) -> Option<Destination> {
        if row.is_some() {
            return None;
        }
        *account = None;
        Some(self.visit_folder_route(MailView::Cached, None, false))
    }

    pub fn set_pinned_filter(&mut self, pinned: bool) {
        self.pinned = pinned;
    }

    /// Snapshots the live route-local filter controls.
    fn filters(&self) -> MailFilters {
        MailFilters {
            query: self.query.clone(),
            unread: self.unread,
            pinned: self.pinned,
            has_file: self.has_file,
            show_archived: self.show_archived,
            relevance: self.relevance,
            sort: self.sort,
        }
    }

    /// Records visit-local filters without treating a sort or filter change as a query edit.
    fn remember_filters(&mut self, query_changed: bool) {
        if let Destination::Pin(pin, previous) = self.current_destination() {
            let edits = PinEdits {
                filters: self.filters(),
                query_edited: query_changed || previous.as_ref().is_some_and(|edits| edits.query_edited),
            };
            let next = Destination::Pin(pin.clone(), Some(edits));
            if self.current_destination() != &next {
                self.history.edit_current(next);
            }
            return;
        }
        if let Some((view, account, pinned)) = self.current_destination().folder_route() {
            let next = if pinned && self.pinned {
                Destination::Pinned(account, self.filters())
            } else {
                Destination::filtered(view, account, self.filters())
            };
            if self.current_destination() != &next {
                if self.is_searching() {
                    self.history.edit_current(next);
                } else {
                    self.replace_current_destination(next);
                }
            }
        }
    }

    /// Restores a remembered filter snapshot and returns its query for the input.
    pub fn restore_filters(&mut self, filters: MailFilters) -> String {
        let MailFilters {
            query,
            unread,
            pinned,
            has_file,
            show_archived,
            relevance,
            sort,
        } = filters;
        self.query = query.clone();
        self.unread = unread;
        self.pinned = pinned;
        self.has_file = has_file;
        self.show_archived = show_archived;
        self.relevance = relevance;
        self.sort = sort;
        query
    }

    pub fn waiting_for_reader(&self) -> bool {
        self.history.has_forward_reader() && self.search_pending()
    }

    /// Keep the current folder when its selected account disappears.
    pub fn clear_missing_account(&mut self) {
        if let Some((view, Some(_), pinned)) = self.current_destination().folder_route() {
            let next = match self.current_destination() {
                Destination::Filtered(_, _, filters) => {
                    Destination::filtered(view, None, filters.clone())
                }
                Destination::Pinned(_, filters) => Destination::Pinned(None, filters.clone()),
                _ => Destination::folder(view, None, pinned),
            };
            self.replace_current_destination(next);
            self.clear_checked();
        }
    }

    /// Returns the active pin when it is no longer present in sidebar preferences.
    fn unpinned_view(&self, prefs: &InboxPrefs) -> Option<&SidebarPin> {
        match self.current_destination() {
            Destination::Pin(pin, _) if !prefs.is_pin(pin) => Some(pin),
            _ => None,
        }
    }

    /// Leaves a pin while clearing filters, returning whether the route changed.
    fn leave_pin_when_clearing_filters(
        &mut self,
        view: MailView,
        account: Option<String>,
    ) -> bool {
        if !self.current_destination_is_pin() {
            return false;
        }
        self.visit(Destination::Folder(view, account));
        self.set_label_scope(None);
        true
    }

    /// Leaving a pin drops its label, but carries a search edited during this visit.
    pub(super) fn leave_sidebar_pin(&mut self) {
        match self.current_destination() {
            Destination::Pin(_, Some(edits)) if edits.query_edited && self.is_searching() => {
                self.set_label_scope(None)
            }
            Destination::Pin(..) => self.reset_route_filters(),
            _ => {}
        }
    }

    /// Applies a sidebar account choice and reports how the visible page must rebuild.
    pub fn select_account(
        &mut self,
        view: MailView,
        account: &mut Option<String>,
        filter: Option<String>,
        drafts_page: bool,
    ) -> AccountChange {
        if *account == filter && !self.current_destination_is_pin() {
            return AccountChange::Unchanged;
        }
        self.leave_sidebar_pin();
        *account = filter.clone();
        if matches!(self.current_destination(), Destination::Pinned(..)) {
            self.visit(Destination::Pinned(filter, self.filters()));
        } else {
            self.visit_folder(view, filter);
        }
        self.clear_checked();
        if drafts_page {
            AccountChange::RebuildUnderDrafts
        } else {
            AccountChange::ShowMail
        }
    }

    /// Moves an overlay search onto global mail while keeping its query.
    pub fn reveal_global_search(
        &mut self,
        view: &mut MailView,
        account: &mut Option<String>,
        query: String,
    ) {
        *account = None;
        *view = MailView::Cached;
        self.clear_checked();
        self.reset_route_filters();
        self.query = query;
        self.visit_folder(*view, None);
    }

    pub fn affected_by_deletion(&self, removed: &SidebarPin) -> bool {
        affected_by_deletion(
            self.history.current(),
            self.label_scope.as_ref(),
            removed,
        )
    }

    pub fn current_destination(&self) -> &Destination {
        self.history.current()
    }

    pub fn current_destination_is_pin(&self) -> bool {
        matches!(self.history.current(), Destination::Pin(..))
    }

    pub fn replace_current_destination(&mut self, destination: Destination) {
        self.history.replace_current(destination);
    }

    pub fn set_label_scope(&mut self, label_scope: Option<LabelScope>) {
        self.label_scope = label_scope;
    }

    pub fn reset_route_filters(&mut self) {
        self.clear_filters();
        self.sort = Sort::Newest;
    }

    /// Clears route-local filters while preserving the explicit sort choice.
    fn clear_filters(&mut self) {
        self.query.clear();
        self.overlay_query_cleared = false;
        self.search_version += 1;
        self.matches = None;
        self.error = None;
        self.unread = false;
        self.pinned = false;
        self.has_file = false;
        self.show_archived = false;
        self.relevance = 0;
        self.label_scope = None;
    }

    pub fn is_searching(&self) -> bool {
        !self.query.is_empty()
    }

    /// A blank overlay edit leaves the underlying mail visit intact until text is entered.
    fn search_input_changed(&mut self, query: &str, mail_page: bool) -> bool {
        if !mail_page && query.is_empty() {
            self.overlay_query_cleared = !self.query.is_empty();
            return false;
        }
        let cleared = std::mem::take(&mut self.overlay_query_cleared);
        query != self.query || (!mail_page && cleared)
    }

    /// Ends an abandoned edit before restoring the mail query on blur.
    pub(super) fn finish_search_edit(&mut self) -> &str {
        self.overlay_query_cleared = false;
        &self.query
    }

    /// Replaces the search text and invalidates results only when it really changed.
    pub fn set_search_query(&mut self, query: String) -> bool {
        if self.query == query {
            return false;
        }
        self.query = query;
        self.remember_filters(true);
        self.checked.clear();
        self.error = None;
        self.matches = None;
        true
    }

    /// Whether search results are still on their way.
    pub fn search_pending(&self) -> bool {
        self.is_searching() && self.matches.is_none() && self.error.is_none()
    }

    pub fn has_active_filters(&self) -> bool {
        !self.query.is_empty()
            || self.unread
            || self.pinned
            || self.has_file
            || self.relevance != 0
            || self.label_scope.is_some()
    }

    pub fn includes(&self, view: MailView, mail: &Summary, now: u64) -> bool {
        let scope = if self.query.is_empty() {
            view.includes_with_archived(mail, now, self.show_archived)
        } else {
            search_match_in_scope(
                self.matches.as_ref(),
                self.current_destination_is_pin()
                    || matches!(self.current_destination(), Destination::Filtered(..)),
                view,
                mail,
                now,
                self.show_archived,
            )
        };
        let accepted = self
            .label_scope
            .as_ref()
            .is_none_or(|label| label.matches(mail));
        scope
            && accepted
            && (!self.unread || mail.unread)
            && (!self.pinned || mail.pinned)
            && (!self.has_file || !mail.attachments.is_empty())
            && (self.relevance == 0 || self.relevance == mail.relevance)
    }

    pub fn compare(&self, a: &Summary, b: &Summary) -> Ordering {
        let date = match self.sort {
            Sort::Newest | Sort::Relevance => b.date.cmp(&a.date),
            Sort::Oldest => a.date.cmp(&b.date),
        };
        if self.sort == Sort::Relevance {
            b.relevance.cmp(&a.relevance).then(date)
        } else {
            date
        }
        .then_with(|| a.id.cmp(&b.id))
    }
}

impl Inbox {
    pub fn reader_heading(
        &self,
        row: usize,
        mail: &Summary,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Stateful<Div>> {
        let action = if mail.pinned {
            MailAction::Unpin
        } else {
            MailAction::Pin
        };
        let mut buttons = vec![
            toolbar_toggle(
                "reader-pin",
                "star",
                if mail.pinned {
                    "Unpin email"
                } else {
                    "Pin email"
                },
                &self.mail_reader_focus[3],
                mail.pinned,
            )
            .on_click(cx.listener(move |inbox, _, _, cx| inbox.act_on(row, action, cx))),
        ];
        if self.reply_available(false) {
            buttons.push(
                reader_icon(
                    "reader-reply",
                    "reply",
                    "Reply",
                    &self.mail_reader_focus[4],
                )
                .on_click(
                    cx.listener(|inbox, _, window, cx| {
                        inbox.compose_from_reader(false, window, cx)
                    }),
                ),
            );
        }
        if self.reply_available(true) {
            buttons.push(
                toolbar_button("reader-forward", "", "Forward", true)
                    .size(px(theme::ICON_CELL))
                    .p_0()
                    .justify_center()
                    .tab_index(0)
                    .child(
                        theme::icon("forward")
                            .size(px(15.))
                            .text_color(rgb(theme::palette().nav_ink)),
                    )
                    .on_click(cx.listener(|inbox, _, window, cx| {
                        inbox.compose_from_reader(true, window, cx);
                    })),
            );
        }
        buttons
    }

    pub fn reader_navigation(&self, cx: &mut Context<Self>) -> Div {
        let row = self.open.unwrap_or(0);
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                reader_icon(
                    "reader-more",
                    "more",
                    "More email actions",
                    &self.mail_reader_focus[0],
                )
                .on_click(cx.listener(|inbox, _, _, cx| {
                    inbox.controls.more_open = !inbox.controls.more_open;
                    cx.notify();
                })),
            )
            .when(self.controls.more_open, |bar| {
                let mut bar = bar;
                if let Some(mail) = self.selected_mail() {
                    for (id, label, action) in [
                        ("reader-read", "Mark read", MailAction::Read),
                        ("reader-unread", "Mark unread", MailAction::Unread),
                        ("reader-inbox", "Move to Inbox", MailAction::Inbox),
                        ("reader-unsnooze", "Unsnooze", MailAction::Unsnooze),
                    ] {
                        if self.view.allows(mail, action, now_millis()) {
                            bar = bar.child(reader_button(id, label).on_click(cx.listener(
                                move |inbox, _, window, cx| {
                                    inbox.controls.more_open = false;
                                    inbox.mail_reader_focus[0].focus(window);
                                    inbox.act(action, cx);
                                },
                            )));
                        }
                    }
                }
                bar
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .child(
                        toolbar_icon(
                            "reader-prev",
                            "prev",
                            "Previous email",
                            &self.mail_reader_focus[1],
                            row != 0,
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| inbox.step_reader(-1, cx))),
                    )
                    .child(
                        toolbar_icon(
                            "reader-next",
                            "next",
                            "Next email",
                            &self.mail_reader_focus[2],
                            row + 1 < self.rows.len(),
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| inbox.step_reader(1, cx))),
                    )
                    .child(
                        toolbar_toggle(
                            "reader-sender-rail",
                            "contacts",
                            if !self.sender_rail_fits {
                                "Widen the reader to show sender info"
                            } else if self.sender_rail_open {
                                "Hide sender info"
                            } else {
                                "Show sender info"
                            },
                            &self.sender_rail_focus,
                            self.sender_rail_open && self.sender_rail_fits,
                        )
                        .map(|button| {
                            if self.sender_rail_fits {
                                button.on_click(cx.listener(|inbox, _, _, cx| {
                                    inbox.sender_rail_open = !inbox.sender_rail_open;
                                    cx.notify();
                                }))
                            } else {
                                button.opacity(0.5).cursor_default()
                            }
                        }),
                    ),
            )
    }

    fn step_reader(&mut self, direction: isize, cx: &mut Context<Self>) {
        if let Some(row) = self.open.and_then(|row| row.checked_add_signed(direction))
            && row < self.rows.len()
        {
            self.selected = row;
            self.open_row(row, cx);
            self.reveal_mail_row(row, ScrollStrategy::Center);
        }
    }
    fn visible_batch(&self) -> impl Iterator<Item = &Summary> {
        self.snapshot
            .iter()
            .flat_map(|snapshot| self.rows.iter().map(|&row| &snapshot.messages[row]))
    }

    pub fn checkbox(&self, row: usize, mail: &Summary, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let identity = (mail.id.clone(), mail.account_id.clone());
        let checked = self.controls.checked.contains(&identity);
        let palette = theme::palette();
        let t = motion::toggle(&format!("check:{}:{}", identity.1, identity.0), checked);
        div()
            .id(("select-message", row))
            .tab_index(0)
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(theme::control_radius()))
            .cursor_pointer()
            .focus(theme::focus_ring)
            .child(
                div()
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .rounded(px(4.))
                    .bg(ui::lerp_rgb(palette.pane, palette.accent, t))
                    .border_color(ui::lerp_rgb(palette.control_border, palette.accent, t))
                    .when(t > 0., |box_control| {
                        box_control.child(
                            theme::icon("check")
                                .size(px(13.))
                                .opacity(t)
                                .text_color(rgb(palette.primary_ink)),
                        )
                    }),
            )
            .on_click(cx.listener(move |inbox, _, _, cx| {
                cx.stop_propagation();
                inbox.toggle_checked(identity.clone(), cx);
            }))
    }

    pub fn toggle_checked(&mut self, identity: (String, String), cx: &mut Context<Self>) {
        if !self.preview || self.action_pending {
            return;
        }
        if let Err(message) = self.controls.toggle_checked(identity) {
            self.status = Some(message.into());
        }
        cx.notify();
    }

    pub fn toggle_selected_checked(&mut self, cx: &mut Context<Self>) {
        let Some(mail) = self.selected_mail() else {
            return;
        };
        let identity = (mail.id.clone(), mail.account_id.clone());
        self.toggle_checked(identity, cx);
    }

    pub fn batch_bar(&self, show_single_actions: bool, cx: &mut Context<Self>) -> Div {
        let count = self.controls.checked.len();
        let all = count > 0
            && self.visible_batch().take(BATCH_LIMIT).all(|mail| {
                self.controls
                    .checked
                    .contains(&(mail.id.clone(), mail.account_id.clone()))
            });
        let can_select = !self.rows.is_empty() && !self.action_pending;
        let mut bar = div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap_1p5()
            .min_h(px(theme::LIST_TOOLBAR_HEIGHT))
            .px(px(theme::row_inset()))
            .py_1()
            .border_b_1()
            .border_color(rgb(theme::palette().rule))
            .child(
                control_base("bulk-select-all", "")
                    .size(px(26.))
                    .p_0()
                    .justify_center()
                    .tooltip(|_, cx| cx.new(|_| ControlTooltip("Select all")).into())
                    .child({
                        let palette = theme::palette();
                        div()
                            .size(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .rounded(px(4.))
                            .when(all, |box_control| {
                                box_control
                                    .bg(rgb(palette.accent))
                                    .border_color(rgb(palette.accent))
                                    .child(
                                        theme::icon("check")
                                            .size(px(12.))
                                            .text_color(rgb(palette.primary_ink)),
                                    )
                            })
                            .when(!all, |box_control| {
                                box_control
                                    .bg(rgb(palette.pane))
                                    .border_color(rgb(palette.control_border))
                            })
                    })
                    .when(!can_select, |button| {
                        button
                            .cursor_default()
                            .text_color(rgb(theme::palette().control_disabled))
                    })
                    .when(can_select, |button| {
                        button
                            .tab_index(0)
                            .border_1()
                            .focus(theme::focus_ring)
                            .hover(|button| button.bg(theme::hover()))
                            .on_click(cx.listener(|inbox, _, _, cx| {
                                if inbox.action_pending {
                                    return;
                                }
                                let visible = inbox
                                    .visible_batch()
                                    .take(BATCH_LIMIT + 1)
                                    .map(|mail| (mail.id.clone(), mail.account_id.clone()))
                                    .collect::<Vec<_>>();
                                if visible
                                    .iter()
                                    .take(BATCH_LIMIT)
                                    .all(|id| inbox.controls.checked.contains(id))
                                {
                                    inbox.controls.checked.clear();
                                } else {
                                    inbox.controls.checked =
                                        visible.iter().take(BATCH_LIMIT).cloned().collect();
                                    if visible.len() > BATCH_LIMIT {
                                        inbox.status =
                                            Some("Selection limited to 200 messages.".into());
                                    }
                                }
                                cx.notify();
                            }))
                    }),
            );
        if count == 0 {
            let all_active = !self.controls.unread
                && !self.controls.pinned
                && !self.controls.has_file
                && !self.controls.show_archived;
            let pill = |id: &'static str, label: &'static str, active: bool| {
                let palette = theme::palette();
                control_base(id, label)
                    .h(px(24.))
                    .px_2()
                    .rounded(px(theme::control_radius()))
                    .text_size(px(theme::PREVIEW_SIZE))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .tab_index(0)
                    .focus(theme::focus_ring)
                    .when(active, |button| {
                        button
                            .bg(rgb(palette.selected))
                            .text_color(rgb(palette.ink))
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!active, |button| {
                        button
                            .text_color(rgb(palette.muted))
                            .hover(|button| {
                                button
                                    .bg(rgb(palette.control_hover))
                                    .text_color(rgb(palette.ink))
                            })
                    })
            };
            bar = bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        pill("quick-filter-all", "All", all_active).on_click(cx.listener(
                            |inbox, _, _, cx| {
                                inbox.controls.unread = false;
                                inbox.controls.pinned = false;
                                inbox.controls.has_file = false;
                                inbox.controls.show_archived = false;
                                inbox.apply_controls(cx);
                            },
                        )),
                    )
                    .child(
                        pill("quick-filter-unread", "Unread", self.controls.unread).on_click(
                            cx.listener(|inbox, _, _, cx| {
                                inbox.controls.unread = !inbox.controls.unread;
                                inbox.apply_controls(cx);
                            }),
                        ),
                    )
                    .child(
                        pill("quick-filter-starred", "Starred", self.controls.pinned).on_click(
                            cx.listener(|inbox, _, _, cx| {
                                inbox.controls.pinned = !inbox.controls.pinned;
                                inbox.apply_controls(cx);
                            }),
                        ),
                    )
                    .child(
                        pill("quick-filter-has-file", "Has file", self.controls.has_file).on_click(
                            cx.listener(|inbox, _, _, cx| {
                                inbox.controls.has_file = !inbox.controls.has_file;
                                inbox.apply_controls(cx);
                            }),
                        ),
                    )
                    .child(
                        pill(
                            "quick-filter-archived",
                            "Show archived",
                            self.controls.show_archived,
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.controls.show_archived = !inbox.controls.show_archived;
                            inbox.apply_controls(cx);
                        })),
                    ),
            );
            if show_single_actions && self.selected_mail().is_some() {
                bar = bar.child(self.mail_controls(false, cx));
            } else if show_single_actions
                && self.undo.is_some()
                && !self.action_pending
                && !self.sync_pending
                && !self
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.syncing)
            {
                bar = bar.child(self.undo_control(false, cx));
            }
            return bar;
        }
        let mut actions = div().flex().items_center().gap_1();
        for (id, icon, label, action) in [
            ("batch-done", "done", "Done", MailAction::Archive),
            ("batch-read", "read", "Mark read", MailAction::Read),
            (
                "batch-snooze",
                "snooze",
                "Snooze",
                MailAction::Snooze {
                    until: now_millis() + 3_600_000,
                },
            ),
            ("batch-trash", "trash", "Move to Trash", MailAction::Trash),
        ] {
            let enabled = count > 0
                && !self.action_pending
                && self.visible_batch().any(|mail| {
                    self.controls
                        .checked
                        .contains(&(mail.id.clone(), mail.account_id.clone()))
                        && self.view.allows(mail, action, now_millis())
                });
            let button = control_base(id, "")
                .size(px(theme::ICON_CELL))
                .p_0()
                .justify_center()
                .child(theme::icon(icon).text_color(rgb(if enabled {
                    theme::palette().nav_ink
                } else {
                    theme::palette().control_disabled
                })))
                .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into());
            actions = actions.child(if enabled {
                button
                    .tab_index(0)
                    .border_1()
                    .focus(theme::focus_ring)
                    .hover(|button| button.bg(theme::hover()))
                    .on_click(cx.listener(move |inbox, _, window, cx| {
                        if matches!(action, MailAction::Trash) {
                            if inbox.action_pending {
                                return;
                            }
                            inbox.controls.batch_trash = true;
                            inbox.mail_control_focus[5].focus(window);
                            cx.notify();
                        } else {
                            inbox.act_checked(action, cx);
                        }
                    }))
            } else {
                button.cursor_default()
            });
        }
        bar = bar.child(actions);
        if show_single_actions
            && self.undo.is_some()
            && !self.action_pending
            && !self.sync_pending
            && !self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.syncing)
        {
            bar = bar.child(self.undo_control(false, cx));
        }
        if count > 0 {
            bar = bar.child(
                div()
                    .font_family(theme::META_FONT)
                    .text_size(px(theme::META_SIZE))
                    .text_color(rgb(theme::palette().muted))
                    .child(format!("{count} selected")),
            );
        }
        bar
    }

    pub fn batch_trash(&self) -> bool {
        self.controls.batch_trash
    }

    pub fn clear_batch_trash(&mut self) {
        self.controls.batch_trash = false;
    }

    pub fn act_checked(&mut self, action: MailAction, cx: &mut Context<Self>) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if self.action_pending || self.sync_pending || snapshot.syncing {
            return;
        }
        let items = self
            .visible_batch()
            .filter_map(|mail| {
                let identity = (mail.id.clone(), mail.account_id.clone());
                (self.controls.checked.contains(&identity)
                    && self.view.allows(mail, action, now_millis()))
                .then_some(identity)
            })
            .collect::<Vec<_>>();
        if items.is_empty() {
            return;
        }
        let api = self.api.clone();
        let csrf = snapshot.csrf.clone();
        let count = items.len();
        self.action_pending = true;
        let work = cx
            .background_executor()
            .spawn(async move { api.batch(&csrf, &items, action) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.action_pending = false;
                inbox.controls.checked.clear();
                match result {
                    Ok(done) if done == count => {
                        let emails = if done == 1 { "email" } else { "emails" };
                        inbox.confirm_action(action, Some(format!("{done} {emails}")), false, cx);
                    }
                    Ok(done) => inbox.failure_notice(
                        "Some updates not confirmed",
                        format!("{done} of {count} went through. Check your mail before retrying."),
                        cx,
                    ),
                    Err(_) => inbox.failure_notice(
                        "Batch update not confirmed",
                        "Check your mail before retrying.".into(),
                        cx,
                    ),
                }
                inbox.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Explicit filter and sort choices take precedence over delayed startup.
    fn apply_controls(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending_startup();
        self.controls.remember_filters(false);
        self.rebuild_filtered_rows(cx);
    }

    /// Search responses update rows without counting as user navigation.
    fn rebuild_filtered_rows(&mut self, cx: &mut Context<Self>) {
        let (selected, opened) = self.row_identities();
        let prev_open_key = self.open_message_key();
        self.rebuild_rows(selected, opened, prev_open_key, cx);
        self.reveal_mail_row(self.selected, ScrollStrategy::Center);
        cx.notify();
    }

    fn leave_pin_when_clearing_filters(&mut self) {
        if self
            .controls
            .leave_pin_when_clearing_filters(self.view, self.account_filter.clone())
        {
            self.cancel_pending_startup();
        }
    }

    pub(crate) fn reveal_search_results(&mut self, query: String, cx: &mut Context<Self>) {
        if self.settings_page.take().is_some() {
            self.close_theme_dialog(cx);
        }
        self.work_page = None;
        self.drafts_page = false;
        self.confirm_trash = None;
        self.cancel_pending_startup();
        self.close_reader(cx);
        self.controls
            .reveal_global_search(&mut self.view, &mut self.account_filter, query);
        self.apply_controls(cx);
        self.refresh_search(cx);
        self.show_pending_unavailable_notice(cx);
    }

    /// A blank edit outside mail must not rewrite the hidden search visit.
    pub fn search(&mut self, query: String, cx: &mut Context<Self>) {
        let mail_page = self.mail_page();
        if !self.controls.search_input_changed(&query, mail_page) {
            return;
        }
        let start = !self.controls.is_searching()
            && matches!(
                self.controls.current_destination(),
                Destination::Folder(..) | Destination::Filtered(..)
            );
        if !query.is_empty() && (!mail_page || start) {
            self.reveal_search_results(query, cx);
        } else if self.controls.set_search_query(query) {
            self.apply_controls(cx);
            self.refresh_search(cx);
        }
    }

    pub fn apply_saved_view_controls(
        &mut self,
        def: &emc2_gpui_prototype::mail::SavedViewDefinition,
        cx: &mut Context<Self>,
    ) {
        let query = def.query.trim().to_owned();
        self.controls.query = query.clone();
        self.search_input
            .update(cx, |input, cx| input.set_text(query, cx));
        self.controls.matches = None;
        self.controls.error = None;
        self.controls.checked.clear();
        self.controls.pinned = false;
        self.controls.has_file = false;
        self.controls.show_archived = false;
        self.controls.unread = def.read_filter == "unread";
        self.controls.relevance = match def.relevance_filter.as_str() {
            "high" | "3" => 3,
            "medium" | "2" => 2,
            "low" | "1" => 1,
            _ => 0,
        };
        self.controls.sort = match def.sort.as_str() {
            "oldest" => Sort::Oldest,
            "relevance" => Sort::Relevance,
            _ => Sort::Newest,
        };
        self.refresh_search(cx);
    }

    pub fn refresh_search(&mut self, cx: &mut Context<Self>) {
        self.controls.search_version += 1;
        let version = self.controls.search_version;
        let query = self.controls.query.clone();
        if query.is_empty() {
            return;
        }
        let api = self.api.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            executor.timer(Duration::from_millis(200)).await;
            if !this
                .update(cx, |inbox, _| inbox.controls.search_version == version)
                .unwrap_or(false)
            {
                return;
            }
            let result = executor.spawn(async move { api.search(&query) }).await;
            this.update(cx, |inbox, cx| {
                let untouched = startup_surface(
                    inbox.mail_page(),
                    inbox.open.is_some(),
                    inbox.composer.is_some(),
                    inbox.setup.is_some(),
                    inbox.pending_source_mail.is_some(),
                );
                match search_completion(
                    &mut inbox.startup_search,
                    inbox.controls.current_destination(),
                    version,
                    inbox.controls.search_version,
                    result.is_err(),
                    untouched,
                ) {
                    SearchCompletion::Stale => return,
                    SearchCompletion::Fallback => {
                        inbox.fallback_to_inbox(cx);
                        return;
                    }
                    SearchCompletion::Apply => {}
                }
                match result {
                    Ok(matches) => {
                        inbox.controls.error = None;
                        inbox.controls.matches = Some(matches);
                    }
                    Err(_) => {
                        inbox.controls.error =
                            Some("Search unavailable. Check the search terms and try again.".into())
                    }
                }
                inbox.rebuild_filtered_rows(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn clear_active_filters(&mut self, cx: &mut Context<Self>) {
        self.leave_pin_when_clearing_filters();
        self.search_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.controls.clear_filters();
        self.apply_controls(cx);
    }

    /// Opens a fresh folder in the selected account without narrowing the current search.
    pub(crate) fn navigate_to_folder(
        &mut self,
        view: MailView,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        self.cancel_pending_startup();
        let destination =
            self.controls
                .visit_folder_route(view, self.account_filter.clone(), pinned);
        self.display_destination(destination, cx);
    }

    pub(crate) fn move_view_history(&mut self, direction: isize, window: &mut Window, cx: &mut Context<Self>) {
        if direction == -1
            && self.open.is_some()
        {
            let key = self.open_message_key();
            self.controls.history.remember_reader(key);
            self.close_reader(cx);
            self.reveal_mail_row(self.selected, ScrollStrategy::Center);
            self.focus.focus(window);
            cx.notify();
            return;
        }
        if direction == 1 && self.open.is_none() && self.controls.waiting_for_reader() {
            return;
        }
        if direction == 1
            && self.open.is_none()
            && let Some((account, id)) = self.controls.history.take_forward_reader()
        {
            let row = self
                .visible_batch()
                .position(|mail| mail.account_id == account && mail.id == id);
            if let Some(row) = row {
                self.selected = row;
                self.open_row(row, cx);
                self.reveal_mail_row(row, ScrollStrategy::Center);
                self.focus.focus(window);
                return;
            }
        }
        let Some(destination) = self.controls.history.move_by(direction).cloned() else {
            return;
        };
        self.controls.checked.clear();
        self.display_destination(destination, cx);
        self.focus.focus(window);
    }

    pub fn search_keys(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let focus = self.search_input.read(cx).focus.clone();
        let key = &event.keystroke;
        if focus.is_focused(window) {
            if key.key == "escape"
                || key.key == "enter" && !self.search_input.read(cx).field.is_composing()
            {
                if key.key == "escape" {
                    self.search_input
                        .update(cx, |input, cx| input.set_text(String::new(), cx));
                } else {
                    let query = self.search_input.read(cx).field.committed().trim().to_owned();
                    if !query.is_empty() {
                        if self.mail_page() {
                            self.search(query, cx);
                        } else {
                            self.reveal_search_results(query, cx);
                        }
                    }
                }
                self.focus.focus(window);
                cx.stop_propagation();
            }
            return true;
        }
        let sequence_pending = self
            .pending_sequence
            .as_ref()
            .is_some_and(|(_, started)| {
                now_millis().saturating_sub(*started) <= SEQUENCE_TIMEOUT_MS
            });
        if self.composer.is_none()
            && !sequence_pending
            && self.interaction.matches_shortcut(
                &emc2_gpui_prototype::interaction::Shortcut::from_keystroke(
                    &key.key,
                    key.key_char.as_deref(),
                    key.modifiers.control,
                    key.modifiers.platform,
                    key.modifiers.alt,
                    key.modifiers.shift,
                ),
                emc2_gpui_prototype::interaction::InteractionAction::Search,
                None,
                cfg!(target_os = "macos"),
            )
        {
            focus.focus(window);
            cx.stop_propagation();
            return true;
        }
        if self.controls.filter_open && key.key == "escape" {
            self.controls.filter_open = false;
            self.mail_header_focus[2].focus(window);
            cx.notify();
            cx.stop_propagation();
            return true;
        }
        false
    }

    pub fn header_controls(
        &self,
        cx: &mut Context<Self>,
    ) -> (gpui::AnyElement, gpui::AnyElement, Vec<gpui::AnyElement>) {
        let controls = &self.controls;
        let in_settings = self.settings_page.is_some();
        let back = if in_settings {
            self.settings_pages.can_go_back()
        } else {
            self.open.is_some() || controls.history.can_move(-1)
        };
        let forward = if in_settings {
            self.settings_pages.can_go_forward()
        } else {
            !(self.open.is_none() && controls.waiting_for_reader())
                && ((self.open.is_none() && controls.history.has_forward_reader())
                    || controls.history.can_move(1))
        };
        let filter = controls.filter_open
            || controls.unread
            || controls.pinned
            || controls.has_file
            || controls.show_archived
            || controls.relevance > 0
            || controls.sort != Sort::Newest;
        let title = div()
            .max_w(px(theme::HEADER_TITLE_WIDTH))
            .flex_none()
            .whitespace_nowrap()
            .text_ellipsis()
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.page_title())
            .into_any_element();
        let mut search = div()
            .flex_basis(px(theme::HEADER_SEARCH_WIDTH))
            .min_w(px(180.));
        // Search narrows to its minimum before the title side gives up space.
        search.style().flex_shrink = Some(1000.);
        let search = search.child(self.search_input.clone()).into_any_element();
        let trailing = vec![
            theme::toolbar_group()
                .child(self.commands_button(cx))
                .child(
                    toolbar_toggle(
                        "mail-filter",
                        "filter",
                        "Filters and sort",
                        &self.mail_header_focus[2],
                        filter,
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| {
                        inbox.controls.filter_open = !inbox.controls.filter_open;
                        cx.notify();
                    })),
                )
                .into_any_element(),
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .when(cfg!(windows), |space| {
                    space
                        .occlude()
                        .window_control_area(gpui::WindowControlArea::Drag)
                })
                .into_any_element(),
            theme::toolbar_group()
                .child(
                    toolbar_icon(
                        "navigation-back",
                        "back",
                        "Back",
                        &self.mail_header_focus[0],
                        back,
                    )
                    .on_click(
                        cx.listener(|inbox, _, window, cx| {
                            if inbox.settings_page.is_some() {
                                inbox.settings_go_back(cx);
                            } else {
                                inbox.move_view_history(-1, window, cx);
                            }
                        }),
                    ),
                )
                .child(
                    toolbar_icon(
                        "navigation-forward",
                        "forward",
                        "Forward",
                        &self.mail_header_focus[1],
                        forward,
                    )
                    .on_click(
                        cx.listener(|inbox, _, window, cx| {
                            if inbox.settings_page.is_some() {
                                inbox.settings_go_forward(cx);
                            } else {
                                inbox.move_view_history(1, window, cx);
                            }
                        }),
                    ),
                )
                .into_any_element(),
        ];
        (title, search, trailing)
    }

    pub fn search_feedback(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let mut rows = Vec::new();
        if let Some(pin) = self.controls.unpinned_view(&self.sidebar.inbox)
            && let Some(resolved) = self.resolve_sidebar_pin(pin)
        {
            let title = unpinned_title(
                pin,
                resolved.source_index,
                &resolved.name,
                self.settings.privacy,
            );
            rows.push(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        filter_button("clear-unpinned-view", "Clear view").on_click(cx.listener(
                            |inbox, _, window, cx| {
                                inbox.controls.sort = Sort::Newest;
                                inbox.clear_active_filters(cx);
                                inbox.focus.focus(window);
                            },
                        )),
                    ),
            );
        }
        if let Some(error) = self.controls.error.as_ref() {
            rows.push(
                div()
                    .px_4()
                    .py_2()
                    .text_color(rgb(theme::palette().muted))
                    .child(error.clone()),
            );
        }
        if motion::popover("mail-filters", self.controls.filter_open).is_some() {
            let filters = div()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(theme::palette().rule))
                    .child(
                        filter_button(
                            "unread-filter",
                            if self.controls.unread {
                                "Unread"
                            } else {
                                "All mail"
                            },
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.controls.unread = !inbox.controls.unread;
                            inbox.apply_controls(cx);
                        })),
                    )
                    .child(
                        filter_button(
                            "relevance-filter",
                            match self.controls.relevance {
                                1 => "Low relevance",
                                2 => "Medium relevance",
                                3 => "High relevance",
                                _ => "All relevance",
                            },
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.controls.relevance = (inbox.controls.relevance + 1) % 4;
                            inbox.apply_controls(cx);
                        })),
                    )
                    .child(
                        filter_button(
                            "sort-filter",
                            match self.controls.sort {
                                Sort::Newest => "Newest",
                                Sort::Oldest => "Oldest",
                                Sort::Relevance => "Relevance",
                            },
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.controls.sort = match inbox.controls.sort {
                                Sort::Newest => Sort::Oldest,
                                Sort::Oldest => Sort::Relevance,
                                Sort::Relevance => Sort::Newest,
                            };
                            inbox.apply_controls(cx);
                        })),
                    )
                    .child(
                        filter_button(
                            "pinned-filter",
                            if self.controls.pinned {
                                "Pinned only"
                            } else {
                                "Include unpinned"
                            },
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.controls.pinned = !inbox.controls.pinned;
                            inbox.apply_controls(cx);
                        })),
                    )
                    .child(
                        filter_button("reset-mail-filters", "Reset filters and sort").on_click(
                            cx.listener(|inbox, _, _, cx| {
                                if inbox
                                    .controls
                                    .unpinned_view(&inbox.sidebar.inbox)
                                    .is_some()
                                {
                                    inbox.leave_pin_when_clearing_filters();
                                }
                                inbox.controls.unread = false;
                                inbox.controls.pinned = false;
                                inbox.controls.has_file = false;
                                inbox.controls.show_archived = false;
                                inbox.controls.relevance = 0;
                                inbox.controls.sort = Sort::Newest;
                                inbox.apply_controls(cx);
                            }),
                        ),
                    );
            rows.push(div().flex_none().child(motion::collapse(
                "mail-filters",
                self.controls.filter_open,
                || filters,
            )));
        }
        rows
    }
}

pub(super) fn show_row_checkbox(preview: bool, hovered: bool, checked: bool) -> bool {
    preview && (hovered || checked)
}

fn toggle_checked_set(
    checked: &mut HashSet<(String, String)>,
    identity: (String, String),
) -> Result<bool, &'static str> {
    if checked.remove(&identity) {
        Ok(false)
    } else if checked.len() == BATCH_LIMIT {
        Err("Selection limited to 200 messages.")
    } else {
        checked.insert(identity);
        Ok(true)
    }
}

fn reader_button(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    toolbar_button(id, label, label, true)
        .tab_index(0)
        .text_color(rgb(theme::palette().nav_ink))
}

fn filter_button(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    control(id, label).tab_index(0).focus(theme::focus_ring)
}

#[cfg(test)]
mod tests {
    use super::{
        AccountChange, BATCH_LIMIT, Controls, MailFilters, PinEdits, Sort, search_completion,
        search_match_in_scope, show_row_checkbox, toggle_checked_set,
    };
    use emc2_gpui_prototype::mail::{Destination, LabelScope, MailView, Summary};
    use emc2_gpui_prototype::sidebar_layout::SidebarPin;
    use std::collections::HashSet;

    fn control_summary(id: &str, account: &str, auto_label: bool) -> Summary {
        let mut value = serde_json::json!({
            "id": id,
            "accountId": account,
            "contentVersion": "v1",
            "sender": "Synthetic",
            "subject": "Subject",
            "preview": "",
            "date": 100,
            "unread": false,
            "pinned": false,
            "archived": false,
            "inboxTab": "primary",
            "labelIds": []
        });
        if auto_label {
            value["autoLabels"] = serde_json::json!([{
                "id": "auto-1",
                "name": "Auto",
                "accountId": account
            }]);
        }
        serde_json::from_value(value).unwrap()
    }

    fn restore_folder(controls: &mut Controls, direction: isize) -> (MailView, Option<String>) {
        let destination = controls.history.move_by(direction).unwrap().clone();
        let (view, account, pinned) = destination.folder_route().unwrap();
        controls.reset_route_filters();
        controls.set_pinned_filter(pinned);
        if let Destination::Filtered(_, _, filters) | Destination::Pinned(_, filters) = destination {
            controls.restore_filters(filters);
        }
        controls.remember_filters(false);
        (view, account)
    }

    #[test]
    fn set_search_query_updates_only_real_changes_inside_a_pin() {
        let mut controls = Controls::new(MailView::Cached);
        controls.visit(Destination::Pin(SidebarPin::AutoLabel("auto-1".into()), None));
        controls.set_label_scope(Some(LabelScope::Auto {
            account: "acc-1".into(),
            id: "auto-1".into(),
        }));
        assert!(controls.set_search_query("project".into()));
        assert_eq!(controls.query, "project");
        assert!(controls.label_scope.is_some(), "pin query edits keep the label scope");
        assert!(!controls.set_search_query("project".into()), "unchanged observer text is a no-op");

        let mut matches = HashSet::new();
        matches.insert(("acc-1".to_owned(), "one".to_owned()));
        matches.insert(("acc-2".to_owned(), "two".to_owned()));
        controls.matches = Some(matches);
        let one = control_summary("one", "acc-1", true);
        let two = control_summary("two", "acc-2", true);
        assert!(controls.includes(MailView::Cached, &one, 0));
        assert!(!controls.includes(MailView::Cached, &two, 0), "the pin label account still excludes the other account");
    }

    #[test]
    fn sorting_a_saved_view_does_not_carry_its_query_to_another_account() {
        let mut controls = Controls::new(MailView::Primary);
        let mut account = Some("a".to_owned());
        controls.visit(Destination::Pin(SidebarPin::Saved("s".into()), None));
        controls.query = "invoice".into();
        controls.sort = Sort::Oldest;
        controls.remember_filters(false);
        let sorted = controls.current_destination().clone();
        controls.select_account(MailView::Cached, &mut account, Some("b".into()), false);
        assert!(!controls.is_searching());
        assert_eq!(
            controls.current_destination(),
            &Destination::Folder(MailView::Cached, Some("b".into()))
        );
        assert_eq!(controls.history.move_by(-1), Some(&sorted));
        let Destination::Pin(_, Some(edits)) = sorted else {
            panic!("missing sorted pin");
        };
        assert_eq!(controls.restore_filters(edits.filters), "invoice");
        assert_eq!(controls.sort, Sort::Oldest);
        controls.leave_sidebar_pin();
        controls.visit_folder(MailView::Cached, Some("a".into()));
        assert!(!controls.is_searching());
        assert_eq!(
            controls.current_destination(),
            &Destination::Folder(MailView::Cached, Some("a".into()))
        );
    }

    #[test]
    fn leaving_an_edited_pin_keeps_the_search_but_not_its_label() {
        for pin in [SidebarPin::Saved("s".into()), SidebarPin::AutoLabel("auto-1".into())] {
            let mut controls = Controls::new(MailView::Primary);
            let mut account = Some("a".to_owned());
            controls.visit(Destination::Pin(pin.clone(), None));
            controls.set_label_scope(Some(LabelScope::Auto {
                account: "a".into(),
                id: "auto-1".into(),
            }));
            assert!(controls.set_search_query("invoice".into()));
            assert!(controls.set_search_query("receipt".into()));
            controls.unread = true;
            controls.sort = Sort::Oldest;
            controls.remember_filters(false);
            let edited = controls.filters();
            controls.matches = Some(HashSet::from([("b".into(), "hit".into())]));
            let mut hit = control_summary("hit", "b", false);
            hit.unread = true;
            assert!(!controls.includes(MailView::Cached, &hit, 0));
            assert_eq!(
                controls.select_account(MailView::Cached, &mut account, Some("b".into()), false),
                AccountChange::ShowMail
            );
            assert_eq!(controls.filters(), edited);
            assert!(controls.label_scope.is_none());
            assert!(controls.includes(MailView::Cached, &hit, 0));
            assert_eq!(
                controls.current_destination(),
                &Destination::Filtered(MailView::Cached, Some("b".into()), edited.clone())
            );
            assert_eq!(
                controls.history.move_by(-1),
                Some(&Destination::Pin(
                    pin,
                    Some(PinEdits {
                        filters: edited,
                        query_edited: true,
                    })
                ))
            );
        }
    }

    #[test]
    fn edited_pin_restores_the_reader_after_search_results_arrive() {
        for pin in [SidebarPin::Saved("s".into()), SidebarPin::AutoLabel("auto-1".into())] {
            let mut controls = Controls::new(MailView::Primary);
            let fresh = Destination::Pin(pin.clone(), None);
            controls.visit(fresh.clone());
            controls.set_search_query("receipt".into());
            let edited = controls.current_destination().clone();
            assert_ne!(edited, fresh);
            let reader = ("a".to_owned(), "hit".to_owned());
            controls.history.remember_reader(Some(reader.clone()));
            assert_eq!(restore_folder(&mut controls, -1), (MailView::Primary, None));
            assert_eq!(controls.history.move_by(1), Some(&edited));
            let Destination::Pin(restored, Some(edits)) = edited else {
                panic!("missing edited pin");
            };
            assert_eq!(restored, pin);
            controls.reset_route_filters();
            assert_eq!(controls.restore_filters(edits.filters), "receipt");
            assert!(controls.waiting_for_reader());
            assert_eq!(
                search_completion(&mut None, controls.current_destination(), 2, 2, false, true),
                super::SearchCompletion::Apply
            );
            controls.matches = Some(HashSet::from([reader.clone()]));
            assert!(!controls.waiting_for_reader());
            assert_eq!(controls.history.take_forward_reader(), Some(reader));
        }
    }

    #[test]
    fn retyping_the_hidden_query_after_clearing_an_overlay_starts_a_global_search() {
        let mut controls = Controls::new(MailView::Primary);
        let mut view = MailView::Sent;
        let mut account = Some("a".to_owned());
        let pin = Destination::Pin(SidebarPin::Saved("s".into()), None);
        controls.visit(pin.clone());
        controls.query = "invoice".into();
        controls.set_label_scope(Some(LabelScope::Auto { account: "a".into(), id: "auto-1".into() }));
        assert!(!controls.search_input_changed("invoice", false));
        assert!(!controls.search_input_changed("", false));
        assert!(!controls.search_input_changed("", false));
        assert_eq!(controls.query, "invoice");
        assert_eq!(controls.current_destination(), &pin);
        assert!(controls.search_input_changed("invoice", false));
        assert!(!controls.search_input_changed("invoice", false));
        controls.reveal_global_search(&mut view, &mut account, "invoice".into());
        assert_eq!((view, account), (MailView::Cached, None));
        assert!(controls.label_scope.is_none());
        assert_eq!(controls.query, "invoice");
        assert_eq!(controls.history.move_by(-1), Some(&pin));
        assert!(!controls.search_input_changed("", false));
        assert_eq!(controls.finish_search_edit(), "invoice");
        assert!(!controls.search_input_changed("invoice", false));
        assert!(controls.search_input_changed("", true));
    }

    #[test]
    fn reveal_global_search_leaves_pin_scope_but_preserves_query() {
        let pin = SidebarPin::AutoLabel("auto-1".into());
        let mut controls = Controls::new(MailView::Cached);
        controls.visit(Destination::Pin(pin.clone(), None));
        controls.set_label_scope(Some(LabelScope::Auto {
            account: "acc-1".into(),
            id: "auto-1".into(),
        }));
        controls.unread = true;
        controls.pinned = true;
        controls.has_file = true;
        controls.relevance = 3;
        controls.query = "pro".into();
        controls.search_version = 7;
        controls.checked.insert(("one".into(), "acc-1".into()));
        controls.matches = Some(HashSet::from([("acc-1".to_owned(), "one".to_owned())]));
        let mut view = MailView::Cached;
        let mut account = Some("acc-1".to_owned());

        controls.reveal_global_search(&mut view, &mut account, "pro".into());

        assert_eq!(view, MailView::Cached);
        assert_eq!(account, None);
        assert_eq!(
            controls.current_destination(),
            &Destination::Filtered(
                MailView::Cached,
                None,
                MailFilters {
                    query: "pro".into(),
                    ..Default::default()
                },
            )
        );
        assert_eq!(
            controls.current_destination().folder_route(),
            Some((MailView::Cached, None, false))
        );
        assert_eq!(controls.query, "pro", "the explicit search text survives");
        assert!(controls.label_scope.is_none());
        assert!(!controls.unread && !controls.pinned && !controls.has_file);
        assert_eq!(controls.relevance, 0);
        assert!(controls.checked.is_empty());
        assert!(controls.matches.is_none(), "pin-scoped results must not leak globally");
        assert!(controls.search_version > 7);
        let len = controls.history.len();
        assert!(controls.set_search_query("project".into()));
        assert_eq!(controls.history.len(), len);
        let mut pending = Some(pin.clone());
        assert_eq!(
            search_completion(
                &mut pending,
                controls.current_destination(),
                7,
                controls.search_version,
                true,
                true,
            ),
            super::SearchCompletion::Stale,
            "a response for the pin-scoped request is obsolete globally"
        );
        assert_eq!(pending, Some(pin.clone()));

        controls.matches = Some(HashSet::from([("acc-2".to_owned(), "two".to_owned())]));
        let two = control_summary("two", "acc-2", false);
        assert!(controls.includes(MailView::Cached, &two, 0));
        let reader = ("acc-2".to_owned(), "two".to_owned());
        controls.history.remember_reader(Some(reader.clone()));
        let before = controls.search_version;
        assert!(controls.history.move_by(-1).is_some());
        assert_eq!(controls.current_destination(), &Destination::Pin(pin, None));
        controls.reset_route_filters();

        let Some(Destination::Filtered(_, _, filters)) = controls.history.move_by(1).cloned()
        else {
            panic!("missing filtered search")
        };
        controls.reset_route_filters();
        let query = controls.restore_filters(filters);
        controls.remember_filters(false);
        assert_eq!(query, "project");
        assert!(controls.waiting_for_reader());
        assert_eq!(
            search_completion(
                &mut None,
                controls.current_destination(),
                before,
                controls.search_version,
                false,
                true,
            ),
            super::SearchCompletion::Stale
        );
        assert_eq!(controls.history.take_forward_reader(), Some(reader.clone()));
        controls.history.remember_reader(Some(reader));
        controls.set_search_query(String::new());
        assert!(!controls.history.has_forward_reader());
        controls.history.move_by(-1);
        assert_eq!(
            controls.history.move_by(1),
            Some(&Destination::Folder(MailView::Cached, None))
        );
    }

    #[test]
    fn global_search_revisions_restore_in_history() {
        let mut controls = Controls::new(MailView::Primary);
        let mut view = MailView::Primary;
        let mut account = None;

        controls.reveal_global_search(&mut view, &mut account, "invoice".into());
        controls.reveal_global_search(&mut view, &mut account, "rec".into());
        assert!(controls.set_search_query("receipt".into()));
        assert_eq!(controls.history.len(), 3);
        assert_eq!(
            controls.current_destination(),
            &Destination::Filtered(
                MailView::Cached,
                None,
                MailFilters {
                    query: "receipt".into(),
                    ..Default::default()
                },
            )
        );

        let reader = ("acc-2".to_owned(), "receipt".to_owned());
        controls.history.remember_reader(Some(reader.clone()));
        assert_eq!(
            restore_folder(&mut controls, -1),
            (MailView::Cached, None)
        );
        assert_eq!(controls.query, "invoice");
        assert_eq!(controls.history.len(), 3);

        assert_eq!(
            restore_folder(&mut controls, 1),
            (MailView::Cached, None)
        );
        assert_eq!(controls.query, "receipt");
        let entries = controls.history.len();
        controls.remember_filters(false);
        assert_eq!(controls.history.len(), entries);
        assert!(controls.history.has_forward_reader());
        assert_eq!(controls.history.take_forward_reader(), Some(reader));
    }

    #[test]
    fn typing_through_an_earlier_query_keeps_both_searches() {
        let mut controls = Controls::new(MailView::Primary);
        let mut view = MailView::Primary;
        let mut account = None;
        controls.reveal_global_search(&mut view, &mut account, "tax".into());
        controls.reveal_global_search(&mut view, &mut account, "t".into());
        for q in ["ta", "tax", "taxe", "taxes"] {
            assert!(controls.set_search_query(q.into()));
        }
        assert_eq!(controls.history.len(), 3);
        assert_eq!(restore_folder(&mut controls, -1), (MailView::Cached, None));
        assert_eq!(controls.query, "tax");
        assert_eq!(restore_folder(&mut controls, 1), (MailView::Cached, None));
        assert_eq!(controls.query, "taxes");
    }

    #[test]
    fn pinned_search_restores_filters_and_sort_across_accounts() {
        let mut controls = Controls::new(MailView::Primary);
        let mut account = None;
        controls.visit_folder_route(MailView::Cached, None, true);
        controls.set_pinned_filter(true);
        assert!(controls.set_search_query("invoice".into()));
        controls.unread = true;
        controls.sort = Sort::Oldest;
        controls.remember_filters(false);
        let expected = controls.filters();
        assert_eq!(controls.select_account(MailView::Cached, &mut account, Some("a".into()), false), AccountChange::ShowMail);
        assert_eq!(restore_folder(&mut controls, -1), (MailView::Cached, None));
        assert_eq!(controls.filters(), expected);
        assert_eq!(restore_folder(&mut controls, 1), (MailView::Cached, Some("a".into())));
        assert_eq!(controls.filters(), expected);
        assert_eq!(controls.current_destination().folder_route(), Some((MailView::Cached, Some("a".into()), true)));
        controls.reset_route_filters();
        controls.clear_missing_account();
        assert_eq!(controls.current_destination().folder_route(), Some((MailView::Cached, None, true)));
        assert_eq!(controls.history.len(), 2);
        assert_eq!(restore_folder(&mut controls, -1), (MailView::Primary, None));
        assert_eq!(restore_folder(&mut controls, 1), (MailView::Cached, None));
        assert_eq!(controls.filters(), expected);
        controls.set_pinned_filter(false);
        controls.remember_filters(false);
        assert!(matches!(controls.current_destination(), Destination::Filtered(MailView::Cached, None, filters) if !filters.pinned && filters.query == "invoice"));
    }

    #[test]
    fn all_cached_leaves_the_pinned_route_but_keeps_the_search() {
        let mut controls = Controls::new(MailView::Primary);
        let account = Some("a".to_owned());
        controls.visit_folder_route(MailView::Cached, account.clone(), true);
        controls.set_pinned_filter(true);
        controls.unread = true;
        controls.sort = Sort::Oldest;
        controls.set_search_query("invoice".into());
        let pinned = controls.filters();
        let mut hit = control_summary("hit", "a", false);
        hit.unread = true;
        controls.matches = Some(HashSet::from([("a".into(), "hit".into())]));
        assert!(!controls.includes(MailView::Cached, &hit, 0));
        controls.visit_folder(MailView::Cached, account.clone());
        assert!(controls.includes(MailView::Cached, &hit, 0));
        let all = MailFilters {
            pinned: false,
            ..pinned.clone()
        };
        assert_eq!(controls.filters(), all);
        assert_eq!(
            restore_folder(&mut controls, -1),
            (MailView::Cached, account.clone())
        );
        assert_eq!(controls.filters(), pinned);
        assert!(matches!(
            controls.current_destination(),
            Destination::Pinned(..)
        ));
        assert_eq!(
            restore_folder(&mut controls, 1),
            (MailView::Cached, account)
        );
        assert_eq!(controls.filters(), all);
    }

    #[test]
    fn equal_searches_collapse_on_navigation_without_losing_the_reader() {
        let mut controls = Controls::new(MailView::Primary);
        let mut view = MailView::Primary;
        let mut account = None;
        controls.reveal_global_search(&mut view, &mut account, "tax".into());
        controls.reveal_global_search(&mut view, &mut account, "t".into());
        controls.set_search_query("tax".into());
        assert_eq!(controls.history.len(), 3);
        assert!(controls.history.can_move(-1));
        assert!(!controls.history.can_move(1));
        let reader = ("a".into(), "m".into());
        controls.history.remember_reader(Some(reader.clone()));
        assert_eq!(restore_folder(&mut controls, -1), (MailView::Primary, None));
        assert_eq!(controls.history.len(), 2);
        assert!(!controls.history.has_forward_reader());
        assert_eq!(restore_folder(&mut controls, 1), (MailView::Cached, None));
        assert_eq!(controls.history.take_forward_reader(), Some(reader));
        controls.reveal_global_search(&mut view, &mut account, "taxes".into());
        restore_folder(&mut controls, -1);
        controls.set_search_query("taxes".into());
        assert!(!controls.history.can_move(1), "only an equal visit is ahead");
        controls.visit_folder(MailView::Sent, None);
        assert_eq!(controls.history.len(), 3);
        assert_eq!(restore_folder(&mut controls, -1), (MailView::Cached, None));
        assert_eq!(controls.query, "taxes");
    }

    #[test]
    fn filtered_mailbox_scope_survives_account_navigation() {
        let mut controls = Controls::new(MailView::Primary);
        let mut view = MailView::Primary;
        let mut account = None;
        controls.reveal_global_search(&mut view, &mut account, "invoice".into());

        let mut sent = control_summary("sent", "a", false);
        sent.direction = Some("sent".into());
        let received = control_summary("in", "a", false);
        controls.matches = Some(HashSet::from([
            ("a".into(), "sent".into()),
            ("a".into(), "in".into()),
        ]));
        controls.visit_folder(MailView::Sent, None);
        assert!(controls.includes(MailView::Sent, &sent, 0));
        assert!(!controls.includes(MailView::Sent, &received, 0));

        let change = controls.select_account(
            MailView::Sent,
            &mut account,
            Some("a".into()),
            false,
        );
        assert_eq!(change, AccountChange::ShowMail);
        assert_eq!(account.as_deref(), Some("a"));
        assert_eq!(
            controls.current_destination(),
            &Destination::Filtered(
                MailView::Sent,
                Some("a".into()),
                MailFilters {
                    query: "invoice".into(),
                    ..Default::default()
                },
            )
        );

        let entries = controls.history.len();
        assert!(controls.set_search_query("payment".into()));
        assert_eq!(controls.history.len(), entries, "query edits replace the scoped stop");
        assert!(controls.set_search_query(String::new()));
        assert_eq!(
            controls.current_destination().folder_route(),
            Some((MailView::Sent, Some("a".into()), false)),
            "clearing search text preserves the deliberate mailbox and account"
        );
        assert!(controls.set_search_query("invoice".into()));
        assert_eq!(controls.history.len(), entries);

        assert_eq!(
            restore_folder(&mut controls, -1),
            (MailView::Sent, None)
        );
        assert_eq!(controls.query, "invoice", "Back restores the unscoped search");
        assert_eq!(
            restore_folder(&mut controls, 1),
            (MailView::Sent, Some("a".into()))
        );
        assert_eq!(controls.query, "invoice", "Forward restores the account-scoped search");

        controls.query = "live-only".into();
        controls.unread = true;
        controls.clear_missing_account();
        assert_eq!(
            controls.current_destination().folder_route(),
            Some((MailView::Sent, None, false))
        );
        let Destination::Filtered(_, _, filters) = controls.current_destination().clone()
        else {
            panic!("missing stored filters")
        };
        controls.reset_route_filters();
        let query = controls.restore_filters(filters);
        assert_eq!(query, "invoice", "disconnect keeps the stored filters, not live edits");
        assert!(!controls.unread);
    }

    #[test]
    fn ordinary_folder_filter_snapshots_restore_without_extra_stops() {
        let mut controls = Controls::new(MailView::Primary);
        controls.unread = true;
        controls.pinned = true;
        controls.sort = Sort::Oldest;
        controls.remember_filters(false);

        controls.visit_folder(MailView::Sent, None);
        let entries = controls.history.len();
        controls.unread = false;
        controls.has_file = true;
        controls.sort = Sort::Relevance;
        controls.remember_filters(false);
        assert_eq!(controls.history.len(), entries, "filter edits must not visit");

        assert_eq!(
            restore_folder(&mut controls, -1),
            (MailView::Primary, None)
        );
        assert!(
            controls.unread && controls.pinned && matches!(controls.sort, Sort::Oldest),
            "Back restores the prior folder's exact filters and sort"
        );
        assert!(!controls.has_file);

        assert_eq!(
            restore_folder(&mut controls, 1),
            (MailView::Sent, None)
        );
        assert!(
            !controls.unread
                && controls.pinned
                && controls.has_file
                && matches!(controls.sort, Sort::Relevance),
            "Forward restores the next folder's exact filters and sort"
        );
    }

    #[test]
    fn clearing_filters_preserves_sort_but_route_reset_does_not() {
        let mut controls = Controls::new(MailView::Cached);
        controls.unread = true;
        controls.sort = Sort::Oldest;
        controls.clear_filters();
        assert!(!controls.unread);
        assert!(
            matches!(controls.sort, Sort::Oldest),
            "clearing filters keeps the explicit sort choice"
        );

        controls.unread = true;
        controls.sort = Sort::Relevance;
        controls.clear_filters();
        assert!(matches!(controls.sort, Sort::Relevance));
        controls.reset_route_filters();
        assert!(matches!(controls.sort, Sort::Newest));
    }

    #[test]
    fn clear_missing_account_keeps_the_folder_route() {
        let mut controls = Controls::new(MailView::Cached);
        controls.visit_folder(MailView::Cached, Some("a".into()));
        controls.checked.insert(("m".into(), "a".into()));
        controls.clear_missing_account();
        assert_eq!(controls.history.len(), 1);
        assert_eq!(
            controls.current_destination(),
            &Destination::Folder(MailView::Cached, None)
        );
        assert!(controls.checked.is_empty());

        controls.visit(Destination::folder(MailView::Cached, Some("a".into()), true));
        controls
            .history
            .remember_reader(Some(("a".into(), "m".into())));
        controls.clear_missing_account();
        assert_eq!(
            controls.current_destination(),
            &Destination::folder(MailView::Cached, None, true)
        );
        assert!(!controls.history.has_forward_reader());

        let pin = Destination::Pin(SidebarPin::AutoLabel("auto".into()), None);
        controls.visit(pin.clone());
        controls.clear_missing_account();
        assert_eq!(controls.current_destination(), &pin);
    }

    #[test]
    fn unpinned_view_is_visible_and_leaves_without_losing_plain_query() {
        use emc2_gpui_prototype::sidebar_layout::InboxPrefs;

        for (pin, plain, private) in [
            (
                SidebarPin::Saved("s".into()),
                "Saved view: Private",
                "Saved view 3",
            ),
            (
                SidebarPin::AutoLabel("l".into()),
                "Auto Label: Private",
                "Auto Label 3",
            ),
        ] {
            let mut prefs = InboxPrefs::default();
            let mut controls = Controls::new(MailView::Cached);
            assert_eq!(controls.unpinned_view(&prefs), None);
            controls.set_label_scope(Some(LabelScope::Auto {
                account: "acc-1".into(),
                id: "auto-1".into(),
            }));
            controls.query = "keep".into();
            controls.visit(Destination::Pin(pin.clone(), None));
            prefs.set_pin(pin.clone(), true);
            assert_eq!(controls.unpinned_view(&prefs), None);
            prefs.set_pin(pin.clone(), false);
            assert_eq!(controls.unpinned_view(&prefs), Some(&pin));
            assert!(controls.label_scope.is_some());
            assert_eq!(super::unpinned_title(&pin, 2, "Private", false), plain);
            assert_eq!(super::unpinned_title(&pin, 2, "Private", true), private);

            assert!(controls.leave_pin_when_clearing_filters(
                MailView::Cached,
                Some("acc-1".into())
            ));
            assert!(controls.label_scope.is_none());
            assert_eq!(controls.query, "keep");
            assert_eq!(controls.unpinned_view(&prefs), None);
            assert_eq!(
                controls.current_destination(),
                &Destination::Folder(MailView::Cached, Some("acc-1".into()))
            );
        }
    }

    #[test]
    fn drafts_account_selection_from_pin_requests_underlying_rebuild() {
        let mut controls = Controls::new(MailView::Cached);
        controls.visit(Destination::Pin(SidebarPin::AutoLabel("auto-1".into()), None));
        controls.set_label_scope(Some(LabelScope::Auto {
            account: "acc-1".into(),
            id: "auto-1".into(),
        }));
        let labelled = control_summary("labelled", "acc-1", true);
        let unlabelled = control_summary("unlabelled", "acc-1", false);
        assert!(controls.includes(MailView::Cached, &labelled, 0));
        assert!(!controls.includes(MailView::Cached, &unlabelled, 0));
        let mut account = Some("acc-1".to_owned());

        let change = controls.select_account(
            MailView::Cached,
            &mut account,
            Some("acc-1".to_owned()),
            true,
        );

        assert_eq!(change, AccountChange::RebuildUnderDrafts);
        assert_eq!(account.as_deref(), Some("acc-1"));
        assert_eq!(
            controls.current_destination(),
            &Destination::Folder(MailView::Cached, Some("acc-1".into()))
        );
        assert!(controls.includes(MailView::Cached, &labelled, 0));
        assert!(controls.includes(MailView::Cached, &unlabelled, 0));
    }

    #[test]
    fn missing_source_enters_global_cached_without_a_scoped_middle_stop() {
        let pin = SidebarPin::AutoLabel("auto-1".into());
        let mut controls = Controls::new(MailView::Primary);
        controls.visit(Destination::Pin(pin.clone(), None));
        let mut account = Some("acc-1".to_owned());
        controls
            .history
            .remember_reader(Some(("acc-1".into(), "reader".into())));

        assert_eq!(controls.visit_source_if_missing(Some(0), &mut account), None);
        assert_eq!(controls.current_destination(), &Destination::Pin(pin.clone(), None));
        assert_eq!(account.as_deref(), Some("acc-1"));
        assert!(controls.history.has_forward_reader(), "an in-scope source does not navigate");

        let entries = controls.history.len();
        let destination = controls
            .visit_source_if_missing(None, &mut account)
            .unwrap();
        assert_eq!(
            destination,
            Destination::Folder(MailView::Cached, None)
        );
        assert_eq!(account, None);
        assert_eq!(controls.history.len(), entries + 1, "only the global Cached stop is added");
        // Back from the source reader remembers it without leaving All cached.
        let source = ("acc-2".to_owned(), "source".to_owned());
        controls.history.remember_reader(Some(source.clone()));
        assert_eq!(controls.current_destination(), &destination);
        assert!(controls.history.has_forward_reader());
        assert!(controls.history.move_by(-1).is_some());
        assert_eq!(
            controls.current_destination(),
            &Destination::Pin(pin, None),
            "Back returns directly to the pin, not a scoped Cached phantom"
        );
        assert!(!controls.history.has_forward_reader());
        assert_eq!(controls.history.move_by(1), Some(&destination));
        assert_eq!(controls.history.take_forward_reader(), Some(source));
    }

    #[test]
    fn startup_search_completion_tracks_real_result_lifecycle() {
        use emc2_gpui_prototype::sidebar_layout::SidebarPin;

        let pin = SidebarPin::Saved("saved-1".into());
        let current = emc2_gpui_prototype::mail::Destination::Pin(pin.clone(), None);
        let rejected: std::result::Result<HashSet<(String, String)>, &str> =
            Err("unmatched quote");
        let success: std::result::Result<HashSet<(String, String)>, &str> = Ok(HashSet::new());
        let mut pending = Some(pin.clone());

        assert_eq!(
            search_completion(&mut pending, &current, 1, 2, rejected.is_err(), true),
            super::SearchCompletion::Stale
        );
        assert_eq!(pending, Some(pin.clone()), "stale results keep the guard");

        assert_eq!(
            search_completion(&mut pending, &current, 2, 2, rejected.is_err(), true),
            super::SearchCompletion::Fallback
        );
        assert_eq!(pending, None, "current rejection consumes the guard");

        pending = Some(pin.clone());
        assert_eq!(
            search_completion(&mut pending, &current, 3, 3, success.is_err(), true),
            super::SearchCompletion::Apply
        );
        assert_eq!(pending, None, "success consumes without redirecting");

        assert_eq!(
            search_completion(&mut pending, &current, 4, 4, rejected.is_err(), true),
            super::SearchCompletion::Apply,
            "a later failure with no startup guard keeps the normal search error"
        );

        let mut cancelled: Option<SidebarPin> = None;
        assert_eq!(
            search_completion(&mut cancelled, &current, 5, 5, rejected.is_err(), true),
            super::SearchCompletion::Apply
        );

        let mut pending = Some(pin.clone());
        let folder = emc2_gpui_prototype::mail::Destination::Folder(MailView::Primary, None);
        assert_eq!(
            search_completion(&mut pending, &folder, 6, 6, rejected.is_err(), true),
            super::SearchCompletion::Apply
        );

        let mut pending = Some(pin.clone());
        assert_eq!(
            search_completion(&mut pending, &current, 7, 7, rejected.is_err(), false),
            super::SearchCompletion::Apply,
            "a touched surface keeps the normal search error"
        );
    }

    #[test]
    fn row_checkbox_appears_only_on_hover_or_when_checked() {
        assert!(!show_row_checkbox(true, false, false));
        assert!(show_row_checkbox(true, true, false));
        assert!(show_row_checkbox(true, false, true));
        assert!(show_row_checkbox(true, true, true));
        assert!(!show_row_checkbox(false, true, true));
    }

    #[test]
    fn keyword_saved_view_matches_stay_inside_saved_mailbox() {
        let mail: Summary = serde_json::from_value(serde_json::json!({
            "id":"m-1",
            "accountId":"acc-1",
            "contentVersion":"v1",
            "sender":"Synthetic",
            "subject":"Subject",
            "preview":"",
            "date":100,
            "unread":true,
            "archived":true,
            "inboxTab":"primary"
        }))
        .unwrap();
        let mut matches = HashSet::new();
        matches.insert(("acc-1".to_owned(), "m-1".to_owned()));

        assert!(search_match_in_scope(
            Some(&matches),
            true,
            MailView::Cached,
            &mail,
            0,
            false
        ));
        assert!(!search_match_in_scope(
            Some(&matches),
            true,
            MailView::Primary,
            &mail,
            0,
            false
        ));
        assert!(search_match_in_scope(
            Some(&matches),
            false,
            MailView::Primary,
            &mail,
            0,
            false
        ));
        assert!(!search_match_in_scope(
            None,
            false,
            MailView::Cached,
            &mail,
            0,
            false
        ));
    }

    #[test]
    fn toggle_checked_set_toggles_and_enforces_batch_limit() {
        let mut checked = HashSet::new();
        let id = ("m1".to_string(), "a1".to_string());
        assert_eq!(toggle_checked_set(&mut checked, id.clone()), Ok(true));
        assert!(checked.contains(&id));
        assert_eq!(toggle_checked_set(&mut checked, id.clone()), Ok(false));
        assert!(!checked.contains(&id));

        for i in 0..BATCH_LIMIT {
            assert_eq!(
                toggle_checked_set(&mut checked, (format!("m{i}"), "a1".to_string())),
                Ok(true)
            );
        }
        assert!(toggle_checked_set(&mut checked, ("overflow".to_string(), "a1".to_string())).is_err());
    }
}
