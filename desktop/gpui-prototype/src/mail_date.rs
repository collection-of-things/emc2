use time::{Date, OffsetDateTime, UtcOffset};

fn local_datetime(milliseconds: u64) -> OffsetDateTime {
    let utc = OffsetDateTime::from_unix_timestamp((milliseconds / 1_000) as i64)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
}

pub fn day(milliseconds: u64) -> Date {
    local_datetime(milliseconds).date()
}

fn month_day(date: Date) -> String {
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

fn timestamp_label(date: OffsetDateTime) -> String {
    let hour = date.hour();
    format!(
        "{}, {}:{:02} {}",
        month_day(date.date()),
        if hour % 12 == 0 { 12 } else { hour % 12 },
        date.minute(),
        if hour < 12 { "AM" } else { "PM" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
