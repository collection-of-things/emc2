use chrono::NaiveDate;
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use laravel::container::Inject;
use laravel::http::{Request, Response, StatusCode};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

use crate::compose_markup::js_whitespace;
use crate::http::handlers::{error, json_body, unreadable_store};
use crate::store::Store;
use crate::wire_json;

pub const INVALID: &str = "Invalid search. Check quotes, fields, and dates.";

pub async fn search(store: Inject<Store>, request: Request) -> Response {
    let query_string = request.uri().query().unwrap_or_default();
    let mut values =
        url::form_urlencoded::parse(query_string.as_bytes()).filter(|(key, _)| key == "query");
    let Some((_, query)) = values.next() else {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid input: expected string, received undefined",
        );
    };
    if values.next().is_some() {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid input: expected string, received array",
        );
    }
    let query = wire_json::literal(&query);
    if wire_json::units(&query).take(8193).count() > 8192 {
        return error(
            StatusCode::BAD_REQUEST,
            "Too big: expected string to have <=8192 characters",
        );
    }
    match tokio::task::spawn_blocking(move || store.search_mail(&query)).await {
        Ok(Ok(result)) => json_body(wire_json::encode(&result)),
        _ => unreadable_store(),
    }
}

pub struct Search {
    terms: Vec<(bool, Term)>,
}

enum Term {
    Before(i64),
    After(i64),
    State(&'static str),
    Account(Vec<Value>),
    Text(&'static [&'static str], String, bool, bool),
}

impl Search {
    pub fn compile(query: &str, accounts: &[Value]) -> Option<Self> {
        let tokens = tokenize(query)?;
        let mut terms = Vec::new();
        for (raw, phrase) in &tokens {
            let negative = raw.starts_with('-');
            let token = raw.strip_prefix('-').unwrap_or(raw);
            if token.is_empty() {
                return None;
            }
            let field = token.split_once(':');
            let (prefix, value) = field.unwrap_or(("", ""));
            let term = match prefix.to_lowercase().as_str() {
                "is" => Term::State(match value.to_lowercase().as_str() {
                    "read" => "read",
                    "unread" => "unread",
                    "pinned" => "pinned",
                    _ => return None,
                }),
                edge @ ("before" | "after") => {
                    static DATE: LazyLock<Regex> =
                        LazyLock::new(|| Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$").unwrap());
                    if !DATE.is_match(value) {
                        return None;
                    }
                    let at = NaiveDate::parse_from_str(value, "%Y-%m-%d")
                        .ok()?
                        .and_hms_opt(0, 0, 0)?
                        .and_utc()
                        .timestamp_millis();
                    if edge == "before" {
                        Term::Before(at)
                    } else {
                        Term::After(at)
                    }
                }
                "account" => {
                    if value.is_empty() {
                        return None;
                    }
                    let alias = value.to_lowercase();
                    let exact = value.contains('@');
                    let needle = normalize(value, exact);
                    Term::Account(
                        accounts
                            .iter()
                            .filter(|account| {
                                ["id", "email"]
                                    .iter()
                                    .any(|key| string(&account[key]).to_lowercase() == alias)
                                    || account["name"].as_str().is_some_and(|name| {
                                        !name.is_empty() && normalize(name, exact) == needle
                                    })
                            })
                            .map(|account| account["id"].clone())
                            .collect(),
                    )
                }
                prefix => {
                    let (keys, text): (&[_], _) = match prefix {
                        "from" => (&["sender", "address"], value),
                        "to" => (&["to", "cc"], value),
                        "subject" => (&["subject"], value),
                        "body" => (&["body"], value),
                        _ => (
                            &[
                                "sender", "address", "to", "cc", "subject", "preview", "body",
                            ],
                            token,
                        ),
                    };
                    let exact = text.contains('@');
                    let needle = normalize(text, exact);
                    if needle.is_empty() {
                        return None;
                    }
                    static LETTERS: LazyLock<Regex> =
                        LazyLock::new(|| Regex::new(r"^\p{L}{4,32}$").unwrap());
                    let fuzzy =
                        !negative && !phrase && field.is_none() && LETTERS.is_match(&needle);
                    Term::Text(keys, needle, exact, fuzzy)
                }
            };
            terms.push((negative, term));
        }
        Some(Self { terms })
    }

    pub fn typo_eligible(&self) -> bool {
        self.terms
            .iter()
            .any(|(_, term)| matches!(term, Term::Text(_, _, _, true)))
    }

    pub fn matches(&self, record: &Value, draft: bool, typos: bool) -> bool {
        if draft
            && self
                .terms
                .iter()
                .any(|(_, term)| matches!(term, Term::State(_)))
        {
            return false;
        }
        self.terms.iter().all(|(negative, term)| {
            let found = match term {
                Term::Before(at) => record["date"]
                    .as_f64()
                    .is_some_and(|date| date < *at as f64),
                Term::After(at) => record["date"]
                    .as_f64()
                    .is_some_and(|date| date >= *at as f64),
                Term::State("read") => record["unread"] != true,
                Term::State("unread") => record["unread"] == true,
                Term::State(_) => record["pinned"] == true,
                Term::Account(ids) => ids.contains(&record["accountId"]),
                Term::Text(keys, needle, exact, fuzzy) => keys.iter().any(|key| {
                    let text = normalize(string(&record[key]), *exact);
                    text.contains(needle)
                        || (typos
                            && *fuzzy
                            && WORDS
                                .find_iter(&text)
                                .any(|word| one_typo(needle, word.as_str())))
                }),
            };
            *negative != found
        })
    }
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub(crate) fn tokenize(query: &str) -> Option<Vec<(String, bool)>> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let (mut quoted, mut phrase) = (false, false);
    for ch in query.chars() {
        if ch == '"' {
            quoted = !quoted;
            phrase = true;
        } else if js_whitespace(ch) && !quoted {
            if phrase || !token.is_empty() {
                tokens.push((std::mem::take(&mut token), phrase));
                phrase = false;
            }
        } else {
            token.push(ch);
        }
    }
    if quoted {
        return None;
    }
    if phrase || !token.is_empty() {
        tokens.push((token, phrase));
    }
    Some(tokens)
}

static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{M}]+").unwrap());
static LATIN_MARKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\p{Script=Latin})\p{M}+").unwrap());

fn normalize(text: &str, exact: bool) -> String {
    let text = text
        .split(js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if text.is_ascii() {
        return text;
    }
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    if exact {
        return nfc.normalize(&text).into_owned();
    }
    let nfd = DecomposingNormalizerBorrowed::new_nfd();
    nfc.normalize(&LATIN_MARKS.replace_all(&nfd.normalize(&text), "$1"))
        .into_owned()
}

fn one_typo(needle: &str, word: &str) -> bool {
    let needle: Vec<_> = wire_json::units(needle).collect();
    let word: Vec<_> = wire_json::units(word).collect();
    if word.len() < 4 || needle.len().abs_diff(word.len()) > 1 {
        return false;
    }
    let i = needle.iter().zip(&word).take_while(|(a, b)| a == b).count();
    if needle.len() == word.len() {
        needle == word
            || needle[i + 1..] == word[i + 1..]
            || (i + 1 < needle.len()
                && needle[i] == word[i + 1]
                && needle[i + 1] == word[i]
                && needle[i + 2..] == word[i + 2..])
    } else if needle.len() > word.len() {
        needle[i + 1..] == word[i..]
    } else {
        needle[i..] == word[i + 1..]
    }
}
