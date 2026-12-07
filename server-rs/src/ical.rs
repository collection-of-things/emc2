use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::{drafts, providers::string};

const LIMIT: usize = 128 * 1024;

type ParseResult<T> = std::result::Result<T, &'static str>;

struct Property<'a> {
    name: String,
    params: HashMap<String, &'a str>,
    value: &'a str,
}

impl<'a> Property<'a> {
    fn read(line: &'a str) -> ParseResult<Self> {
        if line.chars().any(char::is_control) {
            return Err("syntax");
        }
        let mut parts = Vec::new();
        let (mut quote, mut start) = (false, 0);
        for (i, ch) in line.char_indices() {
            if ch == '"' {
                quote = !quote;
            }
            if !quote && matches!(ch, ':' | ';') {
                parts.push(&line[start..i]);
                start = i + 1;
                if ch == ':' {
                    break;
                }
            }
        }
        if start == 0 || line.as_bytes()[start - 1] != b':' {
            return Err("syntax");
        }
        let key = |value: &str| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        let name = parts.remove(0);
        if !key(name) {
            return Err("syntax");
        }
        let mut params = HashMap::new();
        for part in parts {
            let (name, value) = part.split_once('=').ok_or("syntax")?;
            let value =
                if let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    if inner.contains('"') {
                        return Err("syntax");
                    }
                    inner
                } else {
                    if value.is_empty() || value.contains(['"', ':', ';', ',']) {
                        return Err("syntax");
                    }
                    value
                };
            if !key(name) || params.insert(name.to_ascii_uppercase(), value).is_some() {
                return Err("syntax");
            }
        }
        Ok(Self {
            name: name.to_ascii_uppercase(),
            params,
            value: &line[start..],
        })
    }

    fn allows(&self, allowed: &[&str]) -> ParseResult<()> {
        if self
            .params
            .keys()
            .any(|key| !allowed.contains(&key.as_str()))
        {
            return Err("property");
        }
        Ok(())
    }

    fn address(&self) -> ParseResult<&str> {
        if !self
            .value
            .get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case("mailto:"))
        {
            return Err("syntax");
        }
        Ok(&self.value[7..])
    }

    fn text(&self) -> ParseResult<String> {
        let mut result = String::new();
        let mut chars = self.value.chars();
        while let Some(ch) = chars.next() {
            result.push(if ch != '\\' {
                ch
            } else {
                match chars.next() {
                    Some('n' | 'N') => '\n',
                    Some(ch @ ('\\' | ';' | ',')) => ch,
                    _ => return Err("syntax"),
                }
            });
        }
        Ok(result)
    }

    fn date(&self) -> ParseResult<(String, bool)> {
        use chrono::{Datelike, SecondsFormat};
        use jiff::tz::{AmbiguousOffset, TimeZone};
        self.allows(&["VALUE", "TZID"])?;
        let zone = self.params.get("TZID").copied().filter(|s| !s.is_empty());
        let kind = self.params.get("VALUE").copied().unwrap_or("DATE-TIME");
        if kind.eq_ignore_ascii_case("DATE") {
            if zone.is_some()
                || self.value.len() != 8
                || !self.value.bytes().all(|b| b.is_ascii_digit())
            {
                return Err("syntax");
            }
            let date =
                chrono::NaiveDate::parse_from_str(self.value, "%Y%m%d").map_err(|_| "syntax")?;
            if date.year() < 1 {
                return Err("syntax");
            }
            return Ok((date.format("%Y-%m-%d").to_string(), true));
        }
        if !kind.eq_ignore_ascii_case("DATE-TIME") {
            return Err("property");
        }
        let utc = self.value.ends_with('Z');
        let text = self.value.strip_suffix('Z').unwrap_or(self.value);
        if text.len() != 15
            || text.as_bytes()[8] != b'T'
            || text
                .bytes()
                .enumerate()
                .any(|(i, b)| i != 8 && !b.is_ascii_digit())
        {
            return Err("syntax");
        }
        let date =
            chrono::NaiveDateTime::parse_from_str(text, "%Y%m%dT%H%M%S").map_err(|_| "syntax")?;
        if date.year() < 1 || date.format("%Y%m%dT%H%M%S").to_string() != text {
            return Err("syntax");
        }
        if utc {
            if zone.is_some() {
                return Err("syntax");
            }
            return Ok((
                date.and_utc().to_rfc3339_opts(SecondsFormat::Millis, true),
                false,
            ));
        }
        let zone = zone.ok_or("floating-time")?;
        let zone_name_valid = zone == "UTC"
            || zone.split_once('/').is_some_and(|(first, rest)| {
                !first.is_empty()
                    && first
                        .bytes()
                        .all(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'+' | b'-'))
                    && rest.split('/').all(|part| {
                        !part.is_empty()
                            && part.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-')
                            })
                    })
            });
        if date.year() < 1973 || !zone_name_valid {
            return Err("timezone");
        }
        let zone = TimeZone::get(zone).map_err(|_| "timezone")?;
        let civil = date
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string()
            .parse::<jiff::civil::DateTime>()
            .map_err(|_| "syntax")?;
        let candidate = zone.to_ambiguous_zoned_datetime(civil);
        match candidate.offset() {
            AmbiguousOffset::Gap { .. } => Err("nonexistent-time"),
            AmbiguousOffset::Fold { .. } => Err("ambiguous-time"),
            AmbiguousOffset::Unambiguous { .. } => {
                let stamp = candidate
                    .unambiguous()
                    .map_err(|_| "timezone")?
                    .timestamp()
                    .as_second();
                let utc = chrono::DateTime::from_timestamp(stamp, 0).ok_or("syntax")?;
                Ok((utc.to_rfc3339_opts(SecondsFormat::Millis, true), false))
            }
        }
    }
}

pub fn parse(bytes: &[u8]) -> Value {
    match parse_invitation(bytes) {
        Ok(invitation) => json!({"status":"ok","invitation":invitation}),
        Err(reason @ ("syntax" | "limit")) => json!({"status":"invalid","reason":reason}),
        Err(reason) => json!({"status":"unsupported","reason":reason}),
    }
}

fn parse_invitation(bytes: &[u8]) -> ParseResult<Value> {
    if bytes.len() > LIMIT {
        return Err("limit");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "syntax")?;
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
    {
        return Err("syntax");
    }
    if text.split('\n').take(4097).count() > 4096 {
        return Err("limit");
    }
    let mut lines: Vec<String> = Vec::new();
    let mut unfolds = 0;
    for line in text.lines() {
        if line.contains('\r') {
            return Err("syntax");
        }
        if let Some(continuation) = line.strip_prefix([' ', '\t']) {
            unfolds += 1;
            if unfolds > 2048 {
                return Err("limit");
            }
            lines.last_mut().ok_or("syntax")?.push_str(continuation);
        } else {
            lines.push(line.into());
        }
        if lines.last().ok_or("syntax")?.len() > 32768 {
            return Err("limit");
        }
    }
    enum State {
        Start,
        Calendar,
        Event,
        Done,
    }
    use State::*;
    let (mut state, mut seen_event) = (Start, false);
    let (mut calendar, mut event, mut people) = (HashMap::new(), HashMap::new(), Vec::new());
    for line in &lines {
        let property = Property::read(line)?;
        let name = property.name.as_str();
        if matches!(name, "BEGIN" | "END") {
            if !property.params.is_empty() {
                return Err("syntax");
            }
            state = match (name, property.value.to_ascii_uppercase().as_str(), state) {
                ("BEGIN", "VCALENDAR", Start) => Calendar,
                ("BEGIN", "VEVENT", Calendar) => {
                    if seen_event {
                        return Err("event-limit");
                    }
                    seen_event = true;
                    Event
                }
                ("BEGIN", "VTIMEZONE", _) => return Err("timezone"),
                ("BEGIN", _, Calendar | Event) => return Err("property"),
                ("END", "VEVENT", Event) => Calendar,
                ("END", "VCALENDAR", Calendar) => Done,
                _ => return Err("syntax"),
            };
            continue;
        }
        if !matches!(state, Calendar | Event) {
            return Err("syntax");
        }
        if matches!(
            name,
            "RRULE" | "RDATE" | "EXDATE" | "EXRULE" | "RECURRENCE-ID"
        ) {
            return Err("recurrence");
        }
        if matches!(state, Event) && name == "ATTENDEE" {
            if people.len() == 50 {
                return Err("limit");
            }
            people.push(property);
        } else {
            let target = if matches!(state, Event) {
                &mut event
            } else {
                &mut calendar
            };
            if target.insert(property.name.clone(), property).is_some() {
                return Err("syntax");
            }
        }
    }
    if !matches!(state, Done) || !seen_event {
        return Err("syntax");
    }
    for item in calendar.values() {
        if !matches!(
            item.name.as_str(),
            "VERSION" | "PRODID" | "CALSCALE" | "METHOD"
        ) {
            return Err("property");
        }
        item.allows(&[])?;
    }
    if calendar.get("VERSION").is_none_or(|p| p.value != "2.0") {
        return Err("syntax");
    }
    if calendar
        .get("CALSCALE")
        .is_some_and(|p| !p.value.eq_ignore_ascii_case("GREGORIAN"))
    {
        return Err("property");
    }
    let method = calendar
        .get("METHOD")
        .map(|p| p.value.to_ascii_uppercase())
        .ok_or("method")?;
    if !matches!(method.as_str(), "REQUEST" | "CANCEL" | "REPLY") {
        return Err("method");
    }
    for item in event.values() {
        match item.name.as_str() {
            "DTSTART" | "DTEND" => {}
            "ORGANIZER" => item.allows(&["CN"])?,
            "UID" | "SEQUENCE" | "SUMMARY" | "LOCATION" | "DESCRIPTION" | "URL" | "DTSTAMP"
            | "STATUS" | "CREATED" | "LAST-MODIFIED" | "TRANSP" | "CLASS" | "PRIORITY" => {
                item.allows(&[])?
            }
            _ => return Err("property"),
        }
    }
    let get = |key: &str| event.get(key).ok_or("syntax");
    let sequence = event.get("SEQUENCE").map(|p| p.value).unwrap_or("0");
    if sequence.is_empty() || sequence.len() > 10 || !sequence.bytes().all(|b| b.is_ascii_digit()) {
        return Err("syntax");
    }
    let sequence = sequence.parse::<u64>().map_err(|_| "syntax")?;
    let (start, all_day) = get("DTSTART")?.date()?;
    let (end, end_day) = get("DTEND")?.date()?;
    if all_day != end_day {
        return Err("syntax");
    }
    let status = event.get("STATUS").map(|p| p.value.to_ascii_uppercase());
    if status
        .as_deref()
        .is_some_and(|s| !s.is_empty() && !matches!(s, "TENTATIVE" | "CONFIRMED" | "CANCELLED"))
    {
        return Err("property");
    }
    if (method == "CANCEL") != (status.as_deref() == Some("CANCELLED")) {
        return Err("syntax");
    }
    let mut attendees = Vec::new();
    for item in people {
        item.allows(&["CN", "PARTSTAT", "ROLE", "CUTYPE", "RSVP"])?;
        let partstat = item
            .params
            .get("PARTSTAT")
            .copied()
            .unwrap_or("NEEDS-ACTION")
            .to_ascii_uppercase();
        if !matches!(
            partstat.as_str(),
            "NEEDS-ACTION" | "ACCEPTED" | "TENTATIVE" | "DECLINED"
        ) {
            return Err("property");
        }
        attendees.push(json!({"email":item.address()?,"response":partstat}));
    }
    let mut result = json!({"uid":get("UID")?.text()?,"sequence":sequence,"method":method,"organizer":get("ORGANIZER")?.address()?,
        "attendees":attendees,"title":get("SUMMARY")?.text()?,"start":start,"end":end,"allDay":all_day});
    for (key, field) in [
        ("LOCATION", "location"),
        ("DESCRIPTION", "notes"),
        ("URL", "meetLink"),
    ] {
        if let Some(item) = event.get(key) {
            result[field] = json!(if key == "URL" {
                item.value.to_owned()
            } else {
                item.text()?
            });
        }
    }
    drafts::invitation(&result).ok_or("syntax")?;
    Ok(result)
}

pub fn generate(invitation: &Value) -> Result<String> {
    drafts::invitation(invitation).context("Invalid calendar invitation")?;
    let field = |key: &str| string(&invitation[key]);
    let escape = |value: String| {
        value
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace(';', "\\;")
            .replace(',', "\\,")
    };
    let compact = |value: String| value.replace(['-', ':'], "").replace(".000", "");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let stamp = chrono::DateTime::from_timestamp(i64::try_from(now.as_secs())?, 0)
        .context("Invalid calendar timestamp")?;
    let stamp = stamp.format("%Y%m%dT%H%M%SZ");
    let method = field("method")?;
    let mut lines = vec![
        "BEGIN:VCALENDAR".into(),
        "VERSION:2.0".into(),
        "PRODID:-//Emc2//Calendar//EN".into(),
        format!("METHOD:{method}"),
        "BEGIN:VEVENT".into(),
        format!("UID:{}", escape(field("uid")?)),
        format!("SEQUENCE:{}", invitation["sequence"]),
        format!("DTSTAMP:{stamp}"),
        format!("ORGANIZER:mailto:{}", field("organizer")?),
    ];
    for attendee in invitation["attendees"].as_array().into_iter().flatten() {
        lines.push(format!(
            "ATTENDEE;PARTSTAT={}:mailto:{}",
            string(&attendee["response"])?,
            string(&attendee["email"])?
        ));
    }
    lines.push(format!("SUMMARY:{}", escape(field("title")?)));
    let date = if invitation["allDay"] == true {
        ";VALUE=DATE"
    } else {
        ""
    };
    for (name, key) in [("DTSTART", "start"), ("DTEND", "end")] {
        lines.push(format!("{name}{date}:{}", compact(field(key)?)));
    }
    for (name, key) in [
        ("LOCATION", "location"),
        ("DESCRIPTION", "notes"),
        ("URL", "meetLink"),
    ] {
        if invitation.get(key).is_some() {
            let value = field(key)?;
            lines.push(format!(
                "{name}:{}",
                if name == "URL" { value } else { escape(value) }
            ));
        }
    }
    if method == "CANCEL" {
        lines.push("STATUS:CANCELLED".into());
    }
    lines.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
    let mut output = String::new();
    for line in lines {
        let mut len = 0;
        for ch in line.chars() {
            if len + ch.len_utf8() > 75 {
                output.push_str("\r\n ");
                len = 1;
            }
            output.push(ch);
            len += ch.len_utf8();
        }
        output.push_str("\r\n");
    }
    ensure!(output.len() <= LIMIT, "Calendar output exceeds its limit");
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_codec_round_trips_and_rejects_recurrence_and_ambiguous_times() {
        let value = json!({"uid":"synthetic","method":"REQUEST","sequence":3,"organizer":"sender@example.test",
            "title":"Planning, update","start":"2025-11-02T03:30:00.000Z","end":"2025-11-02T04:30:00.000Z",
            "allDay":false,"attendees":[{"email":"reader@example.test","response":"NEEDS-ACTION"}]});
        let rendered = generate(&value).unwrap();
        assert_eq!(parse(rendered.as_bytes())["invitation"], value);
        let recurring = rendered.replace("END:VEVENT", "RRULE:FREQ=DAILY\r\nEND:VEVENT");
        assert_eq!(
            parse(recurring.as_bytes()),
            json!({"status":"unsupported","reason":"recurrence"})
        );
        let ambiguous = rendered.replace(
            "DTSTART:20251102T033000Z",
            "DTSTART;TZID=America/New_York:20251102T013000",
        );
        assert_eq!(
            parse(ambiguous.as_bytes()),
            json!({"status":"unsupported","reason":"ambiguous-time"})
        );
    }
}
