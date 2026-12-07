use std::{collections::BTreeMap, sync::LazyLock};

use regex::{Regex, RegexBuilder};
use serde_json::Value;

use crate::{compose_markup::js_whitespace, wire_json};

use super::mail::text;

const MASK: &str = "••••••••";

pub fn names<'a>(accounts: &[Value], messages: impl IntoIterator<Item = &'a Value>) -> Vec<String> {
    static NAME_PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\p{L}[\p{L}\p{M}’'-]*$").unwrap());
    let mut candidates = accounts
        .iter()
        .map(|a| text(a, "name").to_owned())
        .collect::<Vec<_>>();
    for m in messages {
        let sender = text(m, "sender");
        if sender.contains('<') {
            candidates.extend(recipient_names(sender));
        } else if sender != "Unknown sender" && !sender.contains('@') {
            candidates.push(unquote(sender));
        }
        for field in ["to", "cc", "replyTo"] {
            candidates.extend(recipient_names(text(m, field)));
        }
    }
    let mut names: BTreeMap<_, _> = candidates
        .iter()
        .filter_map(|candidate| {
            let value = candidate
                .split(js_whitespace)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            value
                .chars()
                .any(char::is_alphabetic)
                .then(|| (value.to_lowercase(), value))
        })
        .collect();
    for name in names.values().cloned().collect::<Vec<_>>() {
        for p in name.split(|c| c == ',' || js_whitespace(c)) {
            if NAME_PART.is_match(p)
                && !matches!(
                    p.to_ascii_lowercase().as_str(),
                    "mr" | "mrs" | "ms" | "mx" | "dr"
                )
            {
                names.insert(p.to_lowercase(), p.into());
            }
        }
    }
    names.into_values().collect()
}

pub fn private_names(accounts: &[Value], messages: &[Value]) -> Vec<String> {
    names(accounts, messages)
}

fn unquote(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return value.to_owned();
    };
    let mut chars = inner.chars();
    let mut result = String::new();
    while let Some(c) = chars.next() {
        result.push(if c == '\\' {
            chars.next().unwrap_or(c)
        } else {
            c
        });
    }
    result
}

fn recipient_names(header: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut start = 0;
    let mut angle = None;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in header.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quoted && c == '\\' {
            escaped = true;
            continue;
        }
        if c == '"' && angle.is_none() {
            quoted = !quoted;
            continue;
        }
        if quoted {
            continue;
        }
        match c {
            '<' => angle = Some(i),
            '>' if angle.is_some() => {
                let name =
                    unquote(header[start..angle.take().unwrap()].trim_matches(js_whitespace));
                if !name.is_empty() {
                    names.push(name);
                }
                start = i + 1;
            }
            ':' | ';' if angle.is_none() => start = i + 1,
            ',' if angle.is_none() => {
                let preceding = header[start..i].trim_matches(js_whitespace);
                if preceding.is_empty() || preceding.contains('@') {
                    start = i + 1;
                }
            }
            _ => (),
        }
    }
    names
}

fn decoded(input: &str) -> (String, Vec<(usize, usize)>) {
    let source = input.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|x| x as u8);
    let byte = |i: usize| -> Option<u8> {
        if source.get(i) != Some(&b'%') {
            return None;
        }
        Some((hex(*source.get(i + 1)?)? << 4) | hex(*source.get(i + 2)?)?)
    };
    let mut decoded = String::with_capacity(input.len());
    let mut offsets = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < source.len() {
        let (c, width) = if let Some(first) = byte(i) {
            let width = match first {
                0x00..=0x7f => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 0,
            };
            let mut bytes = [0; 4];
            let value = if width != 0 {
                (0..width)
                    .try_for_each(|j| {
                        bytes[j] = byte(i + 3 * j)?;
                        Some(())
                    })
                    .and_then(|()| std::str::from_utf8(&bytes[..width]).ok())
                    .and_then(|s| s.chars().next())
            } else {
                None
            };
            value.map_or(('\u{fffd}', 3), |c| (c, width * 3))
        } else {
            let c = input[i..].chars().next().unwrap();
            (c, c.len_utf8())
        };
        decoded.push(c);
        offsets.extend(std::iter::repeat_n((i, i + width), c.len_utf8()));
        i += width;
    }
    (decoded, offsets)
}

pub fn redact_text(input: &str, names: &[String]) -> String {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[^\s<>()"',;:]+"#).unwrap());
    static SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)\.[a-z]{2,}").unwrap());
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{M}\p{N}_]").unwrap());
    static STREET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\d{1,6}[A-Za-z]?(?:[ \t]+[\p{Lu}\p{N}][\p{L}\p{N}'.-]{0,40}){2,5}").unwrap()
    });
    static CITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:\p{Lu}[\p{L}'.-]{0,30}[ \t]+){0,2}\p{Lu}[\p{L}'.-]{0,30},[ \t]*[A-Z]{2}[ \t]+[0-9]{5}(?:-[0-9]{4})?").unwrap()
    });
    static STREET_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(street|st|avenue|ave|road|rd|boulevard|blvd|drive|dr|lane|ln|way|place|pl|court|ct|terrace|ter|circle|cir|parkway|pkwy|highway|hwy|trail|trl|square|sq|loop|plaza|plz|crescent)\.?$").unwrap()
    });
    let separator = |c| c == '+' || js_whitespace(c);
    if names.len() > 100
        || names.iter().any(|s| {
            wire_json::units(s).count() > 160
                || s.split(separator).filter(|s| !s.is_empty()).count() > 16
        })
    {
        return if input.is_empty() {
            String::new()
        } else {
            MASK.into()
        };
    }
    let mapping = input.contains('%').then(|| decoded(input));
    let text = mapping.as_ref().map_or(input, |(s, _)| s);
    let mut ranges = Vec::new();
    let mut add = |start: usize, end: usize| {
        ranges.push(mapping.as_ref().map_or((start, end), |(_, offsets)| {
            (offsets[start].0, offsets[end - 1].1)
        }));
    };
    for m in TOKEN.find_iter(text) {
        if let Some(at) = m.as_str().rfind('@').filter(|at| *at > 0)
            && let Some(end) = SUFFIX.find_iter(&m.as_str()[at + 1..]).last()
        {
            add(m.start(), m.start() + at + 1 + end.end());
        }
    }
    let before = |start: usize| text[..start].chars().next_back().unwrap_or('\0');
    let after = |end: usize| text[end..].chars().next().unwrap_or('\0');
    for m in STREET.find_iter(text) {
        let previous = before(m.start());
        if previous.is_alphanumeric() || "_./#$-".contains(previous) {
            continue;
        }
        let mut at = m.start();
        let mut end = None;
        for (i, word) in m.as_str().split_whitespace().enumerate() {
            at += text[at..m.end()].find(word).unwrap() + word.len();
            if i >= 2 && STREET_END.is_match(word) {
                end = Some(at);
            }
        }
        if let Some(end) = end {
            add(m.start(), end);
        }
    }
    for m in CITY.find_iter(text) {
        let previous = before(m.start());
        if !previous.is_alphanumeric() && !"_'.-".contains(previous) && !after(m.end()).is_numeric()
        {
            add(m.start(), m.end());
        }
    }
    let word = |c: char| WORD.is_match(c.encode_utf8(&mut [0; 4]));
    for name in names {
        let pattern = name
            .split(separator)
            .filter(|p| !p.is_empty())
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(r"[\s+]+");
        if pattern.is_empty() {
            continue;
        }
        let re = RegexBuilder::new(&pattern)
            .case_insensitive(true)
            .build()
            .unwrap();
        let mut offset = 0;
        while let Some(m) = re.find_at(text, offset) {
            if !word(before(m.start())) && !word(after(m.end())) {
                add(m.start(), m.end());
                offset = m.end();
            } else {
                offset = m.start() + text[m.start()..].chars().next().unwrap().len_utf8();
            }
        }
    }
    ranges.sort_unstable();
    let mut result = String::new();
    let mut cursor = 0;
    for (start, end) in ranges {
        if start >= cursor {
            result.push_str(&input[cursor..start]);
            result.push_str(MASK);
        }
        cursor = cursor.max(end);
    }
    result.push_str(&input[cursor..]);
    result
}

pub fn address(input: &str, names: &[String]) -> Value {
    if input.trim_matches(js_whitespace).is_empty() {
        return input.into();
    }
    let masked = redact_text(input, names);
    if masked == input {
        MASK.into()
    } else {
        masked.into()
    }
}

pub fn redact_address(input: &str) -> Value {
    address(input, &[])
}

pub fn message_id(value: &Value) -> Value {
    match value.as_str() {
        Some(s) if s.starts_with('<') && s.ends_with('>') => format!("<{MASK}>").into(),
        Some(s) if !s.is_empty() => MASK.into(),
        _ => value.clone(),
    }
}
