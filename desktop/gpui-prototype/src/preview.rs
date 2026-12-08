//! One-line mail previews, matching `previewText` in `shared/mail-content.ts`.

const PREVIEW_SCAN_UNITS: usize = 8192;

fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn is_word_edge(c: Option<&char>) -> bool {
    c.is_some_and(|&c| c.is_alphanumeric() || c == '_')
}

/// Drops `<!-- … -->` comments, keeping an unterminated one as text.
fn strip_comments(text: &[char]) -> Vec<char> {
    let mut output = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with(&['<', '!', '-', '-'])
            && let Some(end) = text[at + 4..]
                .windows(3)
                .position(|window| window == ['-', '-', '>'])
        {
            output.push(' ');
            at += 4 + end + 3;
        } else {
            output.push(text[at]);
            at += 1;
        }
    }
    output
}

/// Drops markdown heading markers: one to six `#` between whitespace.
fn strip_headings(text: &[char]) -> Vec<char> {
    let mut output = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let run = text[at..].iter().take_while(|&&c| c == '#').count();
        let leading = at == 0 || is_js_space(text[at - 1]);
        if run > 0 && run <= 6 && leading && text.get(at + run).is_some_and(|&c| is_js_space(c)) {
            at += run;
        } else if run > 0 {
            output.extend_from_slice(&text[at..at + run]);
            at += run;
        } else {
            output.push(text[at]);
            at += 1;
        }
    }
    output
}

/// Unwraps `**bold**` or `__bold__`, spacing the inner text from adjacent words.
fn strip_paired_emphasis(text: &[char], marker: char) -> Vec<char> {
    let mut output = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at] == marker && text.get(at + 1) == Some(&marker) {
            let inner = at + 2;
            let end = text[inner..]
                .iter()
                .position(|&c| c == marker)
                .map(|offset| inner + offset);
            if let Some(end) = end
                && end > inner
                && text.get(end + 1) == Some(&marker)
            {
                if at > 0 && is_word_edge(text.get(at - 1)) {
                    output.push(' ');
                }
                output.extend_from_slice(&text[inner..end]);
                if is_word_edge(text.get(end + 2)) {
                    output.push(' ');
                }
                at = end + 2;
                continue;
            }
        }
        output.push(text[at]);
        at += 1;
    }
    output
}

/// Plain-text conversion writes image sources as `[url]`; previews drop them,
/// including one cut off by the stored preview length.
fn strip_bracketed_sources(text: &[char]) -> Vec<char> {
    let mut output = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let Some(open) = text[at..].iter().position(|&c| c == '[').map(|i| at + i) else {
            output.extend_from_slice(&text[at..]);
            break;
        };
        let prefix: String = text[open + 1..(open + 7).min(text.len())]
            .iter()
            .flat_map(|c| c.to_lowercase())
            .collect();
        let marker = if prefix.starts_with("https:") {
            7
        } else if prefix.starts_with("http:") {
            6
        } else if prefix.starts_with("cid:") {
            5
        } else {
            0
        };
        if marker == 0 {
            output.extend_from_slice(&text[at..=open]);
            at = open + 1;
            continue;
        }
        let mut close = open + marker;
        while close < text.len() && text[close] != ']' && !is_js_space(text[close]) {
            close += 1;
        }
        if close >= text.len() || text[close] == ']' {
            output.extend_from_slice(&text[at..open]);
            output.push(' ');
            at = close + 1;
        } else {
            output.extend_from_slice(&text[at..=open]);
            at = open + 1;
        }
    }
    output
}

/// Removes HTML comments, markdown heading and emphasis markers and bracketed
/// image sources, then collapses whitespace, so a stored preview reads as one line.
pub fn preview_text(text: &str) -> String {
    let mut units = 0;
    let bounded: Vec<char> = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= PREVIEW_SCAN_UNITS
        })
        .collect();
    let text = strip_comments(&bounded);
    let text = strip_headings(&text);
    let text = strip_paired_emphasis(&text, '*');
    let text = strip_paired_emphasis(&text, '_');
    let text = strip_bracketed_sources(&text);
    let mut output = String::with_capacity(text.len());
    for word in text
        .split(|&c| is_js_space(c))
        .filter(|word| !word.is_empty())
    {
        if !output.is_empty() {
            output.push(' ');
        }
        output.extend(word);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::preview_text;

    #[test]
    fn matches_the_shared_preview_text_cases() {
        assert_eq!(
            preview_text(
                "[https://cdn.example.test/logo.png] We didn't process  your transfer [cid:img1]\n[Action required]"
            ),
            "We didn't process your transfer [Action required]"
        );
        assert_eq!(
            preview_text("Transfer returned [https://www.example.test/content/da"),
            "Transfer returned"
        );
        assert_eq!(
            preview_text("<!-- draft noise --> ### **Deploy** update"),
            "Deploy update"
        );
        assert_eq!(
            preview_text("Launch for**Alice**now"),
            "Launch for Alice now"
        );
        assert_eq!(preview_text("Hello **Alice**!"), "Hello Alice!");
    }

    #[test]
    fn cleans_bot_notification_previews() {
        assert_eq!(
            preview_text(
                "<!-- This is an auto-generated comment: summarize by coderabbit.ai --> ## Walkthrough The change adds a __window icon__ path"
            ),
            "Walkthrough The change adds a window icon path"
        );
        assert_eq!(
            preview_text("<!-- cloudflare-bot-data --> **Latest commit:** 43db5c3"),
            "Latest commit: 43db5c3"
        );
    }

    #[test]
    fn keeps_text_that_only_resembles_markup() {
        assert_eq!(
            preview_text("Issue #42 and ####### seven"),
            "Issue #42 and ####### seven"
        );
        assert_eq!(preview_text("open <!-- comment"), "open <!-- comment");
        assert_eq!(preview_text("a ** b ** c"), "a b c");
        assert_eq!(preview_text("snake_case_name"), "snake_case_name");
        assert_eq!(preview_text("[http] [note]"), "[http] [note]");
        assert_eq!(preview_text("\u{feff}  spaced\t\nout  "), "spaced out");
    }
}
