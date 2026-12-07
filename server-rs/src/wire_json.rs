use serde_json::Value;
use std::fmt::Write;
use zeroize::Zeroizing;

// JSON.stringify escapes unpaired UTF-16 code units. Mark them reversibly in
// Rust strings, doubling a literal marker so it cannot be mistaken for one.
const MARKER: char = '\u{f0000}';

pub fn literal(value: &str) -> String {
    value.replace(MARKER, "\u{f0000}\u{f0000}")
}

pub fn units(value: &str) -> impl Iterator<Item = u16> + '_ {
    let mut chars = value.chars().peekable();
    std::iter::from_fn(move || {
        let ch = chars.next()?;
        if ch == MARKER {
            match chars.peek().copied() {
                Some(MARKER) => {
                    chars.next();
                }
                Some(unit @ '\u{e000}'..='\u{e7ff}') => {
                    chars.next();
                    return Some([Some(unit as u16 - 0xe000 + 0xd800), None]);
                }
                _ => {}
            }
        }
        let mut pair = [0; 2];
        let encoded = ch.encode_utf16(&mut pair);
        Some([Some(encoded[0]), encoded.get(1).copied()])
    })
    .flatten()
    .flatten()
}

pub fn from_units(units: impl IntoIterator<Item = u16>) -> String {
    let mut result = String::new();
    for ch in char::decode_utf16(units) {
        match ch {
            Ok(ch) => {
                result.push(ch);
                if ch == MARKER {
                    result.push(ch);
                }
            }
            Err(unit) => {
                result.push(MARKER);
                result.push(
                    char::from_u32(u32::from(unit.unpaired_surrogate()) - 0xd800 + 0xe000).unwrap(),
                );
            }
        }
    }
    result
}

pub fn decode(bytes: &[u8]) -> serde_json::Result<Value> {
    if !bytes.windows(2).any(|pair| pair == b"\\u")
        && !bytes.windows(4).any(|part| part == "\u{f0000}".as_bytes())
    {
        return serde_json::from_slice(bytes);
    }
    let mut normalized = Zeroizing::new(Vec::with_capacity(bytes.len()));
    let mut offset = 0;
    while offset < bytes.len() {
        let tail = &bytes[offset..];
        if let Some(unit) = escaped_unit(tail).filter(|unit| (0xd800..=0xdfff).contains(unit)) {
            let low = escaped_unit(&tail[6..]).filter(|low| (0xdc00..=0xdfff).contains(low));
            if unit < 0xdc00
                && let Some(low) = low
            {
                if u32::from(unit - 0xd800) * 1024 + u32::from(low - 0xdc00) + 0x10000
                    == MARKER as u32
                {
                    normalized.extend_from_slice(literal("\u{f0000}").as_bytes());
                } else {
                    normalized.extend_from_slice(&tail[..12]);
                }
                offset += 12;
            } else {
                normalized.extend_from_slice("\u{f0000}".as_bytes());
                let marker = char::from_u32(0xe000 + u32::from(unit - 0xd800)).unwrap();
                normalized.extend_from_slice(marker.encode_utf8(&mut [0; 4]).as_bytes());
                offset += 6;
            }
        } else if tail.starts_with("\u{f0000}".as_bytes()) {
            normalized.extend_from_slice("\u{f0000}\u{f0000}".as_bytes());
            offset += 4;
        } else {
            let width = if tail[0] == b'\\' && tail.len() > 1 {
                2
            } else {
                1
            };
            normalized.extend_from_slice(&tail[..width]);
            offset += width;
        }
    }
    serde_json::from_slice(&normalized)
}

fn escaped_unit(bytes: &[u8]) -> Option<u16> {
    let digits = bytes.strip_prefix(b"\\u")?.get(..4)?;
    let digits = std::str::from_utf8(digits).ok()?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(digits, 16).ok()
}

pub fn encode(value: &Value) -> String {
    let json = value.to_string();
    if !json.contains(MARKER) {
        return json;
    }
    let mut restored = String::with_capacity(json.len());
    let mut chars = json.chars().peekable();
    while let Some(value) = chars.next() {
        if value == MARKER {
            match chars.peek().copied() {
                Some(MARKER) => {
                    chars.next();
                }
                Some(unit @ '\u{e000}'..='\u{e7ff}') => {
                    chars.next();
                    write!(restored, "\\u{:04x}", unit as u32 - 0xe000 + 0xd800).unwrap();
                    continue;
                }
                _ => {}
            }
        }
        restored.push(value);
    }
    restored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_unpaired_units_without_confusing_literal_marker_or_escapes() {
        let raw = r#"{"high":"\ud83d","low":"\ude00","pair":"\ud83d\ude00","escaped":"\\ud83d","\ud83d":"\udb80\udc00"}"#;
        let expected =
            r#"{"high":"\ud83d","low":"\ude00","pair":"😀","escaped":"\\ud83d","\ud83d":"󰀀"}"#;
        assert_eq!(encode(&decode(raw.as_bytes()).unwrap()), expected);
        assert_eq!(encode(&decode(expected.as_bytes()).unwrap()), expected);
    }
}
