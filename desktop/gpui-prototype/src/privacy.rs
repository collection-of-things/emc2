//! Privacy word list management and learned owner-name extraction for Settings.
//!
//! Mirrors the Electron reference (`shared/privacy.ts`) and `server-rs`
//! (`http/settings.rs`, `native_reader.rs`) so GPUI Settings stays in sync
//! with the service's redaction engine.

use std::collections::{HashMap, HashSet};

use crate::mail::{Account, PrivacyWords, Summary};

pub const PRIVACY_WORDS_HIDDEN_MAX: usize = 12;
pub const PRIVACY_WORDS_VISIBLE_MAX: usize = 64;
pub const PRIVACY_WORD_LENGTH_MAX: usize = 100;
pub const PRIVACY_WORD_WORDS_MAX: usize = 6;
pub const LEARNED_OWNER_NAMES_MAX: usize = 4;
pub const LEARNED_NAMES_BUDGET: usize = 24;
pub const PRIVACY_MASK: &str = "••••••••";

const JS_WHITESPACE: &str = concat!(
    "\u{0009}\u{000a}\u{000b}\u{000c}\u{000d} \u{00a0}\u{1680}\u{2000}\u{2001}\u{2002}",
    "\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}",
    "\u{202f}\u{205f}\u{3000}\u{feff}",
);

const COMMON_WORDS: [&str; 24] = [
    "the",
    "and",
    "of",
    "to",
    "a",
    "an",
    "in",
    "on",
    "at",
    "by",
    "for",
    "from",
    "with",
    "or",
    "my",
    "your",
    "our",
    "dear",
    "customer",
    "member",
    "user",
    "subscriber",
    "valued",
    "team",
];

const HONORIFICS: [&str; 5] = ["mr", "mrs", "ms", "mx", "dr"];

fn is_js_whitespace(c: char) -> bool {
    c.is_whitespace() || JS_WHITESPACE.contains(c)
}

/// Trims and collapses internal whitespace runs to single ASCII spaces.
pub fn clean_word(value: &str) -> String {
    value
        .split(is_js_whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Validates a user-entered word for Always hide / Never hide.
pub fn validate_privacy_word(raw: &str) -> Result<String, &'static str> {
    let word = clean_word(raw);
    if word.is_empty() || !word.chars().any(char::is_alphabetic) {
        return Err("Enter a name or word containing at least one letter.");
    }
    if word.encode_utf16().count() > PRIVACY_WORD_LENGTH_MAX {
        return Err("Use at most 100 characters.");
    }
    if word
        .split([' ', '+'])
        .filter(|part| !part.is_empty())
        .count()
        > PRIVACY_WORD_WORDS_MAX
    {
        return Err("Use at most 6 words.");
    }
    Ok(word)
}

/// Adds a word to `Always hide`, removing any case-insensitive duplicate from `Never hide`.
pub fn add_hidden_word(words: &PrivacyWords, raw: &str) -> Result<PrivacyWords, &'static str> {
    let word = validate_privacy_word(raw)?;
    let key = word.to_lowercase();
    let mut hidden = words.hidden.clone();
    if let Some(existing) = hidden.iter_mut().find(|item| item.to_lowercase() == key) {
        *existing = word;
    } else {
        if hidden.len() >= PRIVACY_WORDS_HIDDEN_MAX {
            return Err("The hidden list is full (12 names).");
        }
        hidden.push(word);
    }
    let visible = words
        .visible
        .iter()
        .filter(|item| item.to_lowercase() != key)
        .cloned()
        .collect();
    Ok(PrivacyWords { hidden, visible })
}

/// Removes a word from `Always hide`.
pub fn remove_hidden_word(words: &PrivacyWords, target: &str) -> PrivacyWords {
    PrivacyWords {
        hidden: words
            .hidden
            .iter()
            .filter(|item| item.as_str() != target)
            .cloned()
            .collect(),
        visible: words.visible.clone(),
    }
}

/// Adds a word to `Never hide`, removing any case-insensitive duplicate from `Always hide`.
pub fn add_visible_word(words: &PrivacyWords, raw: &str) -> Result<PrivacyWords, &'static str> {
    let word = validate_privacy_word(raw)?;
    let key = word.to_lowercase();
    let mut visible = words.visible.clone();
    if let Some(existing) = visible.iter_mut().find(|item| item.to_lowercase() == key) {
        *existing = word;
    } else {
        if visible.len() >= PRIVACY_WORDS_VISIBLE_MAX {
            return Err("The visible list is full (64 names).");
        }
        visible.push(word);
    }
    let hidden = words
        .hidden
        .iter()
        .filter(|item| item.to_lowercase() != key)
        .cloned()
        .collect();
    Ok(PrivacyWords { hidden, visible })
}

/// Removes a word from `Never hide`.
pub fn remove_visible_word(words: &PrivacyWords, target: &str) -> PrivacyWords {
    PrivacyWords {
        hidden: words.hidden.clone(),
        visible: words
            .visible
            .iter()
            .filter(|item| item.as_str() != target)
            .cloned()
            .collect(),
    }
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

fn recipient_entries(header: &str) -> Vec<(String, String)> {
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
                let left = angle.take().unwrap();
                let name = unquote(header[start..left].trim_matches(is_js_whitespace));
                if !name.is_empty() {
                    names.push((
                        name,
                        header[left + 1..i]
                            .trim_matches(is_js_whitespace)
                            .to_lowercase(),
                    ));
                }
                start = i + 1;
            }
            ':' | ';' if angle.is_none() => start = i + 1,
            ',' if angle.is_none() => {
                let preceding = header[start..i].trim_matches(is_js_whitespace);
                if preceding.is_empty() || preceding.contains('@') {
                    start = i + 1;
                }
            }
            _ => (),
        }
    }
    names
}

fn is_combining_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

fn is_name_part(part: &str) -> bool {
    let mut chars = part.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_alphabetic() {
        return false;
    }
    if !chars.all(|c| c.is_alphabetic() || is_combining_mark(c) || matches!(c, '’' | '\'' | '-'))
    {
        return false;
    }
    let lower = part.to_lowercase();
    !HONORIFICS.contains(&lower.as_str())
}

fn private_names(candidates: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut result = candidates
        .into_iter()
        .map(|name| clean_word(&name))
        .filter(|name| name.chars().any(char::is_alphabetic))
        .collect::<Vec<_>>();
    let parts = result
        .iter()
        .flat_map(|name| name.split([',', ' ']))
        .filter(|part| is_name_part(part))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    result.extend(parts);
    unique_names(result)
}

fn unique_names(candidates: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for name in candidates {
        if !name.is_empty() && seen.insert(name.to_lowercase()) {
            result.push(name);
        }
    }
    result
}

fn owner_sender(mail: &Summary, emails: &HashSet<String>) -> Option<String> {
    let sender = mail.sender.as_str();
    let address = mail
        .address
        .as_deref()
        .unwrap_or("")
        .trim_matches(is_js_whitespace)
        .to_lowercase();
    if sender.is_empty() || sender == "Unknown sender" || !emails.contains(&address) {
        return None;
    }
    if sender.contains('<') {
        recipient_entries(sender).into_iter().next().map(|(n, _)| n)
    } else if sender.contains('@') {
        None
    } else {
        Some(unquote(sender))
    }
}

/// Derives the owner's learned display names and name parts from cached mail.
pub fn learned_owner_names(accounts: &[Account], messages: &[Summary]) -> Vec<String> {
    let emails: HashSet<String> = accounts
        .iter()
        .map(|account| account.email.trim_matches(is_js_whitespace).to_lowercase())
        .collect();
    let mut learned: Vec<(String, usize, bool)> = Vec::new();
    let mut indices: HashMap<String, usize> = HashMap::new();

    for mail in messages {
        let mut seen = HashSet::new();
        let received = [
            mail.to.as_deref().unwrap_or(""),
            mail.cc.as_deref().unwrap_or(""),
        ]
        .into_iter()
        .flat_map(recipient_entries)
        .filter(|(_, email)| emails.contains(email))
        .map(|(name, _)| (name, false));
        let sent = (mail.direction.as_deref() == Some("sent"))
            .then(|| owner_sender(mail, &emails))
            .flatten()
            .map(|name| (name, true));

        for (candidate, is_sent) in received.chain(sent) {
            if is_sent {
                seen.clear();
            }
            let name = clean_word(&candidate);
            let key = name.to_lowercase();
            let words = name.split([' ', '+']).filter(|s| !s.is_empty()).count();
            let length = name.encode_utf16().count();
            if name.contains('@')
                || !name.chars().any(char::is_alphabetic)
                || (if is_sent {
                    length > 100 || words > 8
                } else {
                    length > 60
                        || words > 4
                        || key
                            .split([' ', ','])
                            .filter(|word| !word.is_empty())
                            .all(|word| COMMON_WORDS.contains(&word))
                })
                || !seen.insert(key.clone())
            {
                continue;
            }
            let index = *indices.entry(key).or_insert_with(|| {
                let idx = learned.len();
                learned.push((name, 0, false));
                idx
            });
            learned[index].1 += 1;
            learned[index].2 |= is_sent;
        }
    }

    learned.retain(|(_, count, sent)| *sent || *count >= 2);
    learned.sort_by_key(|(_, count, sent)| (std::cmp::Reverse(*sent), std::cmp::Reverse(*count)));

    let mut top: Vec<(String, bool)> = Vec::new();
    for (name, _, sent) in learned {
        if top.len() >= LEARNED_OWNER_NAMES_MAX {
            break;
        }
        let candidate_names = top
            .iter()
            .map(|(n, _)| n.clone())
            .chain(std::iter::once(name.clone()));
        if private_names(candidate_names).len() <= LEARNED_NAMES_BUDGET {
            top.push((name, sent));
        }
    }

    let sent_parts: HashSet<String> = private_names(
        top.iter()
            .filter(|(_, sent)| *sent)
            .map(|(name, _)| name.clone()),
    )
    .into_iter()
    .map(|name| name.to_lowercase())
    .collect();

    private_names(top.into_iter().map(|(name, _)| name))
        .into_iter()
        .filter(|name| {
            let key = name.to_lowercase();
            !(name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic())
                && (sent_parts.contains(&key) || !COMMON_WORDS.contains(&key.as_str()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(email: &str) -> Account {
        Account {
            id: "acc-1".into(),
            provider: "imap".into(),
            name: Some("Main".into()),
            email: email.into(),
            sync_status: None,
            error: None,
        }
    }

    fn summary(
        sender: &str,
        address: Option<&str>,
        to: Option<&str>,
        cc: Option<&str>,
        direction: Option<&str>,
    ) -> Summary {
        Summary {
            id: "m-1".into(),
            account_id: "acc-1".into(),
            content_version: "1".into(),
            sender: sender.into(),
            address: address.map(ToOwned::to_owned),
            reply_to: None,
            message_id: None,
            thread_id: None,
            references: None,
            to: to.map(ToOwned::to_owned),
            cc: cc.map(ToOwned::to_owned),
            subject: "Hello".into(),
            preview: String::new(),
            date: 1,
            unread: false,
            pinned: false,
            relevance: 0,
            archived: false,
            snoozed_until: None,
            direction: direction.map(ToOwned::to_owned),
            inbox_tab: "primary".into(),
            handled: None,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn validates_and_cleans_privacy_words() {
        assert_eq!(
            validate_privacy_word("  Jane   Doe  "),
            Ok("Jane Doe".to_owned())
        );
        assert!(validate_privacy_word("   ").is_err());
        assert!(validate_privacy_word("12345").is_err());
        assert!(validate_privacy_word(&"a".repeat(101)).is_err());
        assert!(validate_privacy_word("one two three four five six seven").is_err());
        assert!(validate_privacy_word("one two three four five six").is_ok());
    }

    #[test]
    fn hidden_and_visible_lists_deduplicate_and_resolve_conflicts() {
        let words = PrivacyWords::default();
        let words = add_hidden_word(&words, "  Acme  Corp ").unwrap();
        assert_eq!(words.hidden, vec!["Acme Corp"]);

        // Updating casing replaces in place rather than duplicating.
        let words = add_hidden_word(&words, "acme corp").unwrap();
        assert_eq!(words.hidden, vec!["acme corp"]);

        // Moving to visible removes from hidden case-insensitively.
        let words = add_visible_word(&words, "ACME CORP").unwrap();
        assert!(words.hidden.is_empty());
        assert_eq!(words.visible, vec!["ACME CORP"]);

        // Moving back to hidden removes from visible.
        let words = add_hidden_word(&words, "Acme Corp").unwrap();
        assert_eq!(words.hidden, vec!["Acme Corp"]);
        assert!(words.visible.is_empty());

        let words = remove_hidden_word(&words, "Acme Corp");
        assert!(words.hidden.is_empty());
    }

    #[test]
    fn enforces_hidden_and_visible_caps() {
        let mut words = PrivacyWords::default();
        for i in 0..PRIVACY_WORDS_HIDDEN_MAX {
            words = add_hidden_word(&words, &format!("Hidden{i}")).unwrap();
        }
        assert!(add_hidden_word(&words, "HiddenExtra").is_err());
        // Updating an existing entry still works at capacity.
        assert!(add_hidden_word(&words, "hidden0").is_ok());

        let mut visible_words = PrivacyWords::default();
        for i in 0..PRIVACY_WORDS_VISIBLE_MAX {
            visible_words = add_visible_word(&visible_words, &format!("Biz{i}")).unwrap();
        }
        assert!(add_visible_word(&visible_words, "BizExtra").is_err());
    }

    #[test]
    fn learns_owner_names_from_to_cc_and_sent_mail() {
        let accounts = vec![account("alex@example.com")];
        let messages = vec![
            // Single received message is not enough yet.
            summary(
                "Sender One",
                Some("sender1@other.test"),
                Some("Once Only <alex@example.com>"),
                None,
                Some("received"),
            ),
            // Two received messages (To + Cc across two messages) qualify.
            summary(
                "Sender Two",
                Some("sender2@other.test"),
                Some("\"Alex M. Rivera\" <alex@example.com>, Bob <bob@other.test>"),
                Some("Alex M. Rivera <alex@example.com>"),
                Some("received"),
            ),
            summary(
                "Sender Three",
                Some("sender3@other.test"),
                Some("Bob <bob@other.test>"),
                Some("Alex M. Rivera <alex@example.com>"),
                Some("received"),
            ),
            // Common-word received phrase is ignored.
            summary(
                "Store",
                Some("store@shop.test"),
                Some("Valued Customer <alex@example.com>"),
                None,
                Some("received"),
            ),
            summary(
                "Store",
                Some("store@shop.test"),
                Some("Valued Customer <alex@example.com>"),
                None,
                Some("received"),
            ),
            // Single sent message qualifies and ranks ahead of received.
            summary(
                "Dr. Alex Rivera",
                Some("alex@example.com"),
                Some("Bob <bob@other.test>"),
                None,
                Some("sent"),
            ),
        ];

        let learned = learned_owner_names(&accounts, &messages);
        assert!(learned.contains(&"Dr. Alex Rivera".to_owned()));
        assert!(learned.contains(&"Alex M. Rivera".to_owned()));
        assert!(learned.contains(&"Alex".to_owned()));
        assert!(learned.contains(&"Rivera".to_owned()));
        // Single-letter middle initial and honorifics are excluded.
        assert!(!learned.iter().any(|n| n.eq_ignore_ascii_case("m")));
        assert!(!learned.iter().any(|n| n.eq_ignore_ascii_case("dr")));
        // Common words and single-message received names are excluded.
        assert!(!learned.iter().any(|n| n.contains("Valued")));
        assert!(!learned.iter().any(|n| n.contains("Once")));
        // Non-owner recipients are excluded.
        assert!(!learned.iter().any(|n| n == "Bob"));
    }
}
