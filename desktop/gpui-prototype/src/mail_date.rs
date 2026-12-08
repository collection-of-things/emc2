use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

fn local_datetime(milliseconds: u64) -> OffsetDateTime {
    let utc = OffsetDateTime::from_unix_timestamp((milliseconds / 1_000) as i64)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
}

pub fn day(milliseconds: u64) -> Date {
    local_datetime(milliseconds).date()
}

pub fn schedule_preset(now: u64, monday: bool) -> String {
    let today = day(now);
    let days = if monday {
        8 - today.weekday().number_from_monday()
    } else {
        1
    };
    let date = today + Duration::days(days.into());
    format!("{date}T09:00")
}

pub fn schedule_timestamp(value: &str, now: u64) -> Option<u64> {
    let (date, clock) = value.trim().split_once('T')?;
    let (year, date) = date.split_once('-')?;
    let (month, day) = date.split_once('-')?;
    let (hour, minute) = clock.split_once(':')?;
    let date = Date::from_calendar_date(
        year.parse().ok()?,
        Month::try_from(month.parse::<u8>().ok()?).ok()?,
        day.parse().ok()?,
    )
    .ok()?;
    let clock = Time::from_hms(hour.parse().ok()?, minute.parse().ok()?, 0).ok()?;
    let local = PrimitiveDateTime::new(date, clock);
    let offset = UtcOffset::local_offset_at(local.assume_utc()).unwrap_or(UtcOffset::UTC);
    let candidate = local.assume_offset(offset);
    let candidate = local.assume_offset(UtcOffset::local_offset_at(candidate).unwrap_or(offset));
    let at = u64::try_from(candidate.unix_timestamp())
        .ok()?
        .checked_mul(1000)?;
    (local_datetime(at).date() == date
        && local_datetime(at).time() == clock
        && at >= now.saturating_add(60_000)
        && at <= now.saturating_add(366 * 86_400_000))
    .then_some(at)
}

/// The instant `date` starts in local time.
pub fn local_midnight(date: Date) -> OffsetDateTime {
    let local = PrimitiveDateTime::new(date, Time::MIDNIGHT);
    let offset = UtcOffset::local_offset_at(local.assume_utc()).unwrap_or(UtcOffset::UTC);
    let candidate = local.assume_offset(offset);
    local.assume_offset(UtcOffset::local_offset_at(candidate).unwrap_or(offset))
}

pub fn month_day(date: Date) -> String {
    let month = date.month().to_string();
    format!("{} {}", &month[..3], date.day())
}

pub fn group_label(date: Date, today: Date) -> String {
    if date == today {
        "Today".to_owned()
    } else if today.previous_day() == Some(date) {
        "Yesterday".to_owned()
    } else {
        month_day(date)
    }
}

pub fn full_date(milliseconds: u64) -> String {
    timestamp_label(local_datetime(milliseconds))
}

/// The local time of day, as `9:05 AM`.
pub fn clock(milliseconds: u64) -> String {
    clock_label(local_datetime(milliseconds))
}

fn timestamp_label(date: OffsetDateTime) -> String {
    format!("{}, {}", month_day(date.date()), clock_label(date))
}

fn clock_label(date: OffsetDateTime) -> String {
    let hour = date.hour();
    format!(
        "{}:{:02} {}",
        if hour % 12 == 0 { 12 } else { hour % 12 },
        date.minute(),
        if hour < 12 { "AM" } else { "PM" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_presets_and_local_validation() {
        let now = 1796212800000;
        let tomorrow = schedule_preset(now, false);
        let monday = schedule_preset(now, true);
        assert!(schedule_timestamp(&tomorrow, now).is_some());
        assert!(
            schedule_timestamp(&monday, now).unwrap() > schedule_timestamp(&tomorrow, now).unwrap()
        );
        assert_eq!(schedule_timestamp("2026-02-30T09:00", now), None);
        assert_eq!(schedule_timestamp("2025-12-01T09:00", now), None);
    }

    #[test]
    fn group_and_reader_labels_handle_the_day_boundary() {
        let noon = OffsetDateTime::from_unix_timestamp(1796212800).unwrap();
        assert_eq!(timestamp_label(noon), "Dec 2, 12:00 PM");
        let today = noon.date();
        assert_eq!(group_label(today, today), "Today");
        assert_eq!(
            group_label(today.previous_day().unwrap(), today),
            "Yesterday"
        );
    }
}
