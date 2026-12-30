//! Workspace pages backed by the mail service: Today, Calendar, Projects, Agent review, Contacts.

use serde::Deserialize;
use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

use crate::mail_date;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkPage {
    Today,
    Calendar,
    Projects,
    Agents,
    Contacts,
}

impl WorkPage {
    pub const ALL: [Self; 5] = [
        Self::Today,
        Self::Calendar,
        Self::Projects,
        Self::Agents,
        Self::Contacts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Calendar => "Calendar",
            Self::Projects => "Projects",
            Self::Agents => "Agent review",
            Self::Contacts => "Contacts",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Calendar => "calendar",
            Self::Projects => "projects",
            Self::Agents => "agents",
            Self::Contacts => "contacts",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Today => "Replies and follow-ups tracked from your email.",
            Self::Calendar => "Events, deadlines, follow-ups and snoozed email by day.",
            Self::Projects => "Work grouped by project, with its email and decisions.",
            Self::Agents => "Actions assistants prepared. Nothing runs until you approve it.",
            Self::Contacts => "Saved contacts and the people you recently emailed.",
        }
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    NeedsReply,
    NeedsWork,
    Waiting,
    Done,
    Cancelled,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsReply => "Needs reply",
            Self::NeedsWork => "Needs work",
            Self::Waiting => "Waiting",
            Self::Done => "Done",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Commitment {
    pub id: String,
    pub account_id: String,
    pub source_mail_id: String,
    pub text: String,
    #[serde(default)]
    pub reason: String,
    pub status: Status,
    pub due_at: Option<u64>,
    pub due_date: Option<String>,
    pub follow_up_at: Option<u64>,
    pub project_id: Option<String>,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub source_unavailable: bool,
}

impl Commitment {
    pub fn open(&self) -> bool {
        !matches!(self.status, Status::Done | Status::Cancelled)
    }

    /// The deadline day, as Electron's `deadlineDate`: date-only deadlines keep their stored day.
    pub fn deadline(&self) -> Option<Date> {
        self.due_date
            .as_deref()
            .and_then(parse_date)
            .or_else(|| self.due_at.map(utc_day))
    }

    pub fn due(&self, now: u64) -> bool {
        self.open() && self.follow_up_at.is_some_and(|at| at <= now)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TodayTab {
    #[default]
    Open,
    Waiting,
    Completed,
}

impl TodayTab {
    pub const ALL: [Self; 3] = [Self::Open, Self::Waiting, Self::Completed];

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Waiting => "Waiting",
            Self::Completed => "Completed",
        }
    }

    pub fn includes(self, item: &Commitment) -> bool {
        match self {
            Self::Open => item.open(),
            Self::Waiting => item.status == Status::Waiting,
            Self::Completed => !item.open(),
        }
    }
}

/// Orders work as Today lists it: due follow-ups, then deadlines, then the newest change.
pub fn sort_work(items: &mut [&Commitment], now: u64) {
    items.sort_by(|a, b| {
        b.due(now)
            .cmp(&a.due(now))
            .then_with(|| match (a.deadline(), b.deadline()) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub source_mail_ids: Vec<String>,
    #[serde(default)]
    pub account_ids: Vec<String>,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub id: String,
    pub project_id: String,
    pub text: String,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: String,
    pub account_id: String,
    pub action: String,
    pub status: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub source_changed: bool,
    #[serde(default)]
    pub digest: String,
    pub receipt: Option<Receipt>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Receipt {
    pub at: u64,
    pub message: String,
}

impl Proposal {
    pub fn pending(&self) -> bool {
        self.status == "pending"
    }

    pub fn action_label(&self) -> &'static str {
        match self.action.as_str() {
            "send" => "Send email",
            "draft" => "Save draft",
            "archive" => "Archive email",
            "read" => "Mark as read",
            _ => "Action",
        }
    }

    pub fn status_label(&self) -> &'static str {
        match self.status.as_str() {
            "pending" => "Waiting for review",
            "executing" => "Running",
            "succeeded" => "Done",
            "failed" => "Failed",
            "rejected" => "Rejected",
            _ => "Result unknown",
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.payload[key]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }

    pub fn subject(&self) -> Option<&str> {
        self.text("subject")
    }

    pub fn body(&self) -> Option<&str> {
        self.text("body")
    }

    pub fn recipients(&self, field: &str) -> Vec<&str> {
        self.payload[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str())
            .collect()
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Workspace {
    pub commitments: Vec<Commitment>,
    pub projects: Vec<Project>,
    pub decisions: Vec<Decision>,
    pub proposals: Vec<Proposal>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub all_day: bool,
    pub account_id: Option<String>,
    pub location: Option<String>,
    #[serde(default)]
    pub cancelled: bool,
    pub work_session: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default)]
pub struct CalendarFeed {
    pub events: Vec<CalendarEvent>,
    pub google: Vec<GoogleWindow>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct GoogleWindow {
    pub account_id: String,
    pub synced_at: u64,
}

impl CalendarFeed {
    fn synced_at(&self, account: Option<&str>) -> u64 {
        self.google
            .iter()
            .find(|window| Some(window.account_id.as_str()) == account)
            .map_or(0, |window| window.synced_at)
    }
}

/// Joins feeds for overlapping ranges, keeping each event from the most recently synced window.
pub fn merge_feeds(feeds: Vec<CalendarFeed>) -> Vec<CalendarEvent> {
    let mut events: Vec<(u64, CalendarEvent)> = Vec::new();
    for feed in feeds {
        let synced: Vec<u64> = feed
            .events
            .iter()
            .map(|event| feed.synced_at(event.account_id.as_deref()))
            .collect();
        for (event, synced) in feed.events.into_iter().zip(synced) {
            let seen = events
                .iter_mut()
                .find(|(_, seen)| seen.id == event.id && seen.account_id == event.account_id);
            match seen {
                Some(seen) if seen.0 < synced => *seen = (synced, event),
                Some(_) => {}
                None => events.push((synced, event)),
            }
        }
    }
    events.into_iter().map(|(_, event)| event).collect()
}

impl CalendarEvent {
    /// The local days the event covers; all-day events end on an exclusive date.
    pub fn days(&self) -> Option<(Date, Date)> {
        if self.all_day {
            let start = parse_date(&self.start)?;
            let end = parse_date(&self.end)?.previous_day()?.max(start);
            Some((start, end))
        } else {
            let start = parse_instant(&self.start)?;
            let end = parse_instant(&self.end)?.max(start);
            Some((
                mail_date::day(start),
                mail_date::day(end.saturating_sub(1).max(start)),
            ))
        }
    }

    pub fn starts_at(&self) -> Option<u64> {
        (!self.all_day)
            .then(|| parse_instant(&self.start))
            .flatten()
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SavedContact {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub email: String,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RecentRecipient {
    pub id: String,
    pub account_id: String,
    pub email: String,
    pub last_sent_at: u64,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecipientSuggestion {
    pub id: String,
    pub account_id: String,
    pub email: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ContactList {
    pub saved: Vec<SavedContact>,
    pub recent: Vec<RecentRecipient>,
    pub hidden: Vec<RecipientSuggestion>,
}

/// What the Calendar draws on one day, in Electron's order: events, deadlines, follow-ups, snoozes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum EntryKind {
    Event,
    Deadline,
    FollowUp,
    Snoozed,
}

impl EntryKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Event => "Event",
            Self::Deadline => "Deadline",
            Self::FollowUp => "Follow-up",
            Self::Snoozed => "Snoozed email",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: EntryKind,
    pub title: String,
    pub at: Option<u64>,
    /// The email the entry came from, opened when the entry is chosen.
    pub mail_id: Option<String>,
}

/// One snoozed email as the Calendar shows it on the day it returns.
pub struct Snooze<'a> {
    pub mail_id: &'a str,
    pub subject: &'a str,
    pub until: u64,
}

pub fn day_entries(
    day: Date,
    events: &[CalendarEvent],
    commitments: &[Commitment],
    snoozed: &[Snooze<'_>],
) -> Vec<Entry> {
    let mut entries: Vec<Entry> = events
        .iter()
        .filter(|event| !event.cancelled)
        .filter(|event| {
            event
                .days()
                .is_some_and(|(start, end)| start <= day && day <= end)
        })
        .map(|event| Entry {
            kind: EntryKind::Event,
            title: event.title.clone(),
            at: event.starts_at(),
            mail_id: None,
        })
        .collect();
    for item in commitments.iter().filter(|item| item.open()) {
        let source = (!item.source_unavailable).then(|| item.source_mail_id.clone());
        if item.deadline() == Some(day) {
            entries.push(Entry {
                kind: EntryKind::Deadline,
                title: item.text.clone(),
                at: None,
                mail_id: source.clone(),
            });
        }
        if let Some(at) = item.follow_up_at.filter(|&at| mail_date::day(at) == day) {
            entries.push(Entry {
                kind: EntryKind::FollowUp,
                title: item.text.clone(),
                at: Some(at),
                mail_id: source,
            });
        }
    }
    entries.extend(
        snoozed
            .iter()
            .filter(|mail| mail_date::day(mail.until) == day)
            .map(|mail| Entry {
                kind: EntryKind::Snoozed,
                title: mail.subject.to_owned(),
                at: Some(mail.until),
                mail_id: Some(mail.mail_id.to_owned()),
            }),
    );
    entries.sort_by(|a, b| {
        a.at.is_some()
            .cmp(&b.at.is_some())
            .then(a.at.cmp(&b.at))
            .then(a.kind.cmp(&b.kind))
    });
    entries
}

pub fn first_of_month(day: Date) -> Date {
    day.replace_day(1).unwrap_or(day)
}

pub fn shift_month(month: Date, by: i32) -> Date {
    let index = month.year() * 12 + i32::from(u8::from(month.month())) - 1 + by;
    Date::from_calendar_date(
        index.div_euclid(12),
        Month::try_from(index.rem_euclid(12) as u8 + 1).unwrap_or(Month::January),
        1,
    )
    .unwrap_or(month)
}

/// The Monday-first weeks that show `month`, padded with the neighbouring months' days.
pub fn month_grid(month: Date) -> Vec<Date> {
    let first = first_of_month(month);
    let start = first - Duration::days(i64::from(first.weekday().number_days_from_monday()));
    let next = shift_month(first, 1);
    let mut days = Vec::with_capacity(42);
    let mut day = start;
    while day < next || days.len() % 7 != 0 {
        days.push(day);
        day = day.next_day().unwrap_or(day);
    }
    days
}

/// The service range for one month, from its first midnight to the next month's, as Electron's
/// `monthRange` asks for it: the service only returns a synced Google Calendar window for the
/// exact range it was synced with.
pub fn month_range(month: Date, midnight: impl Fn(Date) -> OffsetDateTime) -> (String, String) {
    let instant = |day: Date| {
        let utc = midnight(day).to_offset(UtcOffset::UTC);
        format!(
            "{}T{:02}:{:02}:{:02}.000Z",
            utc.date(),
            utc.hour(),
            utc.minute(),
            utc.second()
        )
    };
    let first = first_of_month(month);
    (instant(first), instant(shift_month(first, 1)))
}

pub fn month_title(month: Date) -> String {
    format!("{} {}", month.month(), month.year())
}

pub fn parse_date(value: &str) -> Option<Date> {
    let mut parts = value.splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = Month::try_from(parts.next()?.parse::<u8>().ok()?).ok()?;
    let day = parts.next()?;
    (value.len() == 10)
        .then(|| Date::from_calendar_date(year, month, day.parse().ok()?).ok())
        .flatten()
}

/// Parses the ISO instants the service stores, such as `2026-12-09T10:00:00.000Z`.
pub fn parse_instant(value: &str) -> Option<u64> {
    let (date, rest) = value.split_once('T')?;
    let date = parse_date(date)?;
    let (clock, offset) = match rest.strip_suffix('Z') {
        Some(clock) => (clock, UtcOffset::UTC),
        None => {
            let split = rest.rfind(['+', '-'])?;
            let (clock, offset) = rest.split_at(split);
            let sign = if offset.starts_with('-') { -1 } else { 1 };
            let (hours, minutes) = offset[1..].split_once(':')?;
            let offset = UtcOffset::from_hms(
                sign * hours.parse::<i8>().ok()?,
                sign * minutes.parse::<i8>().ok()?,
                0,
            )
            .ok()?;
            (clock, offset)
        }
    };
    let clock = clock.split('.').next()?;
    let mut fields = clock.splitn(3, ':');
    let time = Time::from_hms(
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next().unwrap_or("0").parse().ok()?,
    )
    .ok()?;
    let at = PrimitiveDateTime::new(date, time).assume_offset(offset);
    u64::try_from(at.unix_timestamp()).ok()?.checked_mul(1000)
}

fn utc_day(milliseconds: u64) -> Date {
    time::OffsetDateTime::from_unix_timestamp((milliseconds / 1000) as i64)
        .map(|at| at.date())
        .unwrap_or(Date::MIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_feeds_keep_the_most_recently_synced_copy() {
        let feed = |synced: u64, title: &str| -> CalendarFeed {
            serde_json::from_value(serde_json::json!({
                "events": [{"id": "e", "title": title, "start": "2026-12-31", "end": "2027-01-02", "allDay": true, "accountId": "g"}],
                "google": [{"accountId": "g", "syncedAt": synced}],
            }))
            .unwrap()
        };
        let titles = |feeds| -> Vec<String> {
            merge_feeds(feeds)
                .into_iter()
                .map(|event| event.title)
                .collect()
        };
        assert_eq!(titles(vec![feed(1, "Old"), feed(2, "New")]), ["New"]);
        assert_eq!(titles(vec![feed(2, "New"), feed(1, "Old")]), ["New"]);
    }

    fn date(year: i32, month: u8, day: u8) -> Date {
        Date::from_calendar_date(year, Month::try_from(month).unwrap(), day).unwrap()
    }

    fn commitment(json: serde_json::Value) -> Commitment {
        let mut base = serde_json::json!({
            "id": "c", "accountId": "a", "sourceMailId": "m", "text": "Reply",
            "status": "needs-reply", "updatedAt": 1,
        });
        base.as_object_mut()
            .unwrap()
            .extend(json.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn today_tabs_follow_electron_filters() {
        let open = commitment(serde_json::json!({}));
        let waiting = commitment(serde_json::json!({"status": "waiting"}));
        let done = commitment(serde_json::json!({"status": "done"}));
        let cancelled = commitment(serde_json::json!({"status": "cancelled"}));
        let pick = |tab: TodayTab| {
            [&open, &waiting, &done, &cancelled]
                .iter()
                .filter(|item| tab.includes(item))
                .count()
        };
        assert_eq!(
            [
                pick(TodayTab::Open),
                pick(TodayTab::Waiting),
                pick(TodayTab::Completed)
            ],
            [2, 1, 2]
        );
    }

    #[test]
    fn deadlines_keep_their_stored_day() {
        let dated = commitment(serde_json::json!({"dueDate": "2026-12-10", "dueAt": 0}));
        assert_eq!(dated.deadline(), Some(date(2026, 12, 10)));
        // The pilot stored date-only deadlines at noon UTC.
        let pilot = commitment(serde_json::json!({"dueAt": 1_796_904_000_000u64}));
        assert_eq!(pilot.deadline(), Some(date(2026, 12, 10)));
        assert_eq!(commitment(serde_json::json!({})).deadline(), None);
    }

    #[test]
    fn instants_parse_with_any_offset() {
        assert_eq!(
            parse_instant("2026-12-10T12:00:00.000Z"),
            Some(1_796_904_000_000)
        );
        assert_eq!(
            parse_instant("2026-12-10T16:00:00+04:00"),
            Some(1_796_904_000_000)
        );
        assert_eq!(
            parse_instant("2026-12-10T07:30:00-04:30"),
            Some(1_796_904_000_000)
        );
        assert_eq!(parse_instant("2026-12-10"), None);
        assert_eq!(parse_date("2026-02-30"), None);
    }

    #[test]
    fn month_grid_starts_on_monday_and_fills_whole_weeks() {
        let grid = month_grid(date(2026, 12, 9));
        assert_eq!(grid.first(), Some(&date(2026, 11, 30)));
        assert_eq!(grid.last(), Some(&date(2027, 1, 3)));
        assert_eq!(grid.len() % 7, 0);
        let dubai = |day: Date| {
            day.midnight()
                .assume_offset(UtcOffset::from_hms(4, 0, 0).unwrap())
        };
        assert_eq!(
            month_range(date(2026, 12, 9), dubai),
            (
                "2026-11-30T20:00:00.000Z".to_owned(),
                "2026-12-31T20:00:00.000Z".to_owned()
            )
        );
        assert_eq!(shift_month(date(2026, 12, 1), 1), date(2027, 1, 1));
        assert_eq!(shift_month(date(2026, 1, 1), -1), date(2025, 12, 1));
    }

    #[test]
    fn all_day_events_end_on_an_exclusive_date() {
        let event: CalendarEvent = serde_json::from_value(serde_json::json!({
            "id": "e", "title": "Offsite", "start": "2026-12-10", "end": "2026-12-12", "allDay": true,
        }))
        .unwrap();
        assert_eq!(event.days(), Some((date(2026, 12, 10), date(2026, 12, 11))));
        let entries = day_entries(date(2026, 12, 11), &[event.clone()], &[], &[]);
        assert_eq!(entries.len(), 1);
        assert!(day_entries(date(2026, 12, 12), &[event], &[], &[]).is_empty());
    }

    #[test]
    fn day_entries_list_open_deadlines_only() {
        let open = commitment(serde_json::json!({"dueDate": "2026-12-10"}));
        let done = commitment(serde_json::json!({"dueDate": "2026-12-10", "status": "done"}));
        let entries = day_entries(date(2026, 12, 10), &[], &[open, done], &[]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EntryKind::Deadline);
        assert_eq!(entries[0].mail_id.as_deref(), Some("m"));
    }
}
