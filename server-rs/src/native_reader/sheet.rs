use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::LazyLock;

use super::{CssScanState, Declaration, parse_declarations};

/// A desktop reading pane, above the usual mobile breakpoints.
pub const DESKTOP_WIDTH: f64 = 900.0;
pub const SHEET_TEXT_LIMIT: usize = 128 * 1024;
pub const SHEET_RULE_LIMIT: usize = 2000;
pub const SHEET_SELECTOR_LIMIT: usize = 4000;
pub const SELECTOR_COMPOUND_LIMIT: usize = 8;
pub const ELEMENT_CLASS_LIMIT: usize = 32;
pub const MATCH_STEP_LIMIT: usize = 500_000;
pub const APPLIED_DECLARATION_LIMIT: usize = 60_000;

#[derive(Clone, Default)]
pub struct ElementInfo {
    pub name: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
}

#[derive(Default)]
/// Bounds selector matching work for one message. Once exhausted, sheet rules stop applying but inline styles still do.
pub struct MatchBudget {
    pub steps: usize,
    pub applied: usize,
    pub stopped: bool,
}

impl MatchBudget {
    fn step(&mut self) -> bool {
        if self.steps >= MATCH_STEP_LIMIT {
            self.stopped = true;
            return false;
        }
        self.steps += 1;
        true
    }

    fn declarations(&mut self, count: usize) -> bool {
        if self.applied + count > APPLIED_DECLARATION_LIMIT {
            self.stopped = true;
            return false;
        }
        self.applied += count;
        true
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Combinator {
    Descendant,
    Child,
}

#[derive(Clone, Default)]
struct Compound {
    type_name: Option<String>,
    universal: bool,
    id: Option<String>,
    classes: Vec<String>,
}

#[derive(Clone)]
struct Selector {
    parts: Vec<Compound>,
    combinators: Vec<Combinator>,
    specificity: (usize, usize, usize),
}

#[derive(Clone)]
struct Entry {
    selector: Selector,
    declarations: Rc<[Declaration]>,
    order: usize,
}

#[derive(Clone, Hash, PartialEq, Eq)]
enum Key {
    Id(String),
    Class(String),
    Type(String),
    Universal,
}

/// A parsed sender stylesheet indexed for bounded selector matching. Rules keep only declarations the reader knows how to type.
pub struct Sheet {
    entries: Vec<Entry>,
    index: HashMap<Key, Vec<usize>>,
}

#[derive(Default)]
pub struct Matched {
    pub normal: Vec<Declaration>,
    pub important: Vec<Declaration>,
}

impl Sheet {
    pub fn parse(sources: &[String]) -> Self {
        let mut input = String::new();
        for source in sources {
            if input.len() >= SHEET_TEXT_LIMIT {
                break;
            }
            let left = SHEET_TEXT_LIMIT - input.len();
            let mut end = source.len().min(left);
            while !source.is_char_boundary(end) {
                end -= 1;
            }
            input.push_str(&source[..end]);
            input.push('\n');
        }
        let input = clean_css(&input);
        let mut entries = Vec::new();
        let mut selectors = 0usize;
        let mut rules = 0usize;
        parse_rules(&input, 0, &mut entries, &mut rules, &mut selectors);
        let mut index: HashMap<Key, Vec<usize>> = HashMap::new();
        for (position, entry) in entries.iter().enumerate() {
            index.entry(entry.key()).or_default().push(position);
        }
        Self { entries, index }
    }

    /// Finds sheet declarations for one element. `path` ends at that element.
    pub fn matches(&self, path: &[ElementInfo], budget: &mut MatchBudget) -> Matched {
        let mut result = Matched::default();
        if budget.stopped || path.is_empty() {
            return result;
        }
        let element = path.last().unwrap();
        let mut candidates = BTreeSet::new();
        if let Some(id) = &element.id {
            candidates.extend(
                self.index
                    .get(&Key::Id(id.clone()))
                    .into_iter()
                    .flatten()
                    .copied(),
            );
        }
        for class in &element.classes {
            candidates.extend(
                self.index
                    .get(&Key::Class(class.clone()))
                    .into_iter()
                    .flatten()
                    .copied(),
            );
        }
        candidates.extend(
            self.index
                .get(&Key::Type(element.name.clone()))
                .into_iter()
                .flatten()
                .copied(),
        );
        candidates.extend(
            self.index
                .get(&Key::Universal)
                .into_iter()
                .flatten()
                .copied(),
        );

        let mut matched = Vec::new();
        for position in candidates {
            if !budget.step() {
                return result;
            }
            let entry = &self.entries[position];
            if entry.selector.matches(path, budget) {
                matched.push(entry);
            }
            if budget.stopped {
                return result;
            }
        }
        matched.sort_by_key(|entry| (entry.selector.specificity, entry.order));
        for entry in matched {
            if !budget.declarations(entry.declarations.len()) {
                return result;
            }
            for declaration in entry.declarations.iter() {
                if declaration.important {
                    result.important.push(declaration.clone());
                } else {
                    result.normal.push(declaration.clone());
                }
            }
        }
        result
    }
}

impl Entry {
    fn key(&self) -> Key {
        let compound = self.selector.parts.last().unwrap();
        if let Some(id) = &compound.id {
            Key::Id(id.clone())
        } else if let Some(class) = compound.classes.last() {
            Key::Class(class.clone())
        } else if let Some(name) = &compound.type_name {
            Key::Type(name.clone())
        } else {
            Key::Universal
        }
    }
}

impl Selector {
    fn matches(&self, path: &[ElementInfo], budget: &mut MatchBudget) -> bool {
        self.matches_part(self.parts.len() - 1, path.len() - 1, path, budget)
    }

    fn matches_part(
        &self,
        part: usize,
        position: usize,
        path: &[ElementInfo],
        budget: &mut MatchBudget,
    ) -> bool {
        if !compound_matches(&self.parts[part], &path[position], budget) {
            return false;
        }
        if part == 0 {
            return true;
        }
        if position == 0 || budget.stopped {
            return false;
        }
        match self.combinators[part - 1] {
            Combinator::Child => self.matches_part(part - 1, position - 1, path, budget),
            Combinator::Descendant => {
                for ancestor in (0..position).rev() {
                    if self.matches_part(part - 1, ancestor, path, budget) {
                        return true;
                    }
                    if budget.stopped {
                        return false;
                    }
                }
                false
            }
        }
    }
}

fn compound_matches(compound: &Compound, element: &ElementInfo, budget: &mut MatchBudget) -> bool {
    if !budget.step() {
        return false;
    }
    if let Some(name) = &compound.type_name
        && name != &element.name
    {
        return false;
    }
    if let Some(id) = &compound.id
        && element.id.as_ref() != Some(id)
    {
        return false;
    }
    for class in &compound.classes {
        if !budget.step() {
            return false;
        }
        if !element.classes.iter().any(|item| item == class) {
            return false;
        }
    }
    compound.universal
        || compound.type_name.is_some()
        || compound.id.is_some()
        || !compound.classes.is_empty()
}

fn clean_css(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut scan = CssScanState::default();
    let mut chars = input.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if !scan.masked() && c == '/' && matches!(chars.peek(), Some((_, '*'))) {
            chars.next();
            result.push(' ');
            let mut asterisk = false;
            for (_, inner) in chars.by_ref() {
                if asterisk && inner == '/' {
                    break;
                }
                asterisk = inner == '*';
            }
        } else if !scan.masked() && c == '<' && input[index..].starts_with("<!--") {
            for _ in 0..3 {
                chars.next();
            }
            result.push(' ');
        } else if !scan.masked() && c == '-' && input[index..].starts_with("-->") {
            for _ in 0..2 {
                chars.next();
            }
            result.push(' ');
        } else {
            scan.push(c);
            result.push(c);
        }
    }
    result
}

fn skip_space(input: &str, mut position: usize) -> usize {
    while input
        .as_bytes()
        .get(position)
        .is_some_and(u8::is_ascii_whitespace)
    {
        position += 1;
    }
    position
}

fn scan_structure(input: &str, position: usize) -> usize {
    let mut scan = CssScanState::default();
    for (offset, c) in input[position..].char_indices() {
        let index = position + offset;
        if scan.push(c) && matches!(c, '{' | '}' | ';') {
            return index;
        }
    }
    input.len()
}

fn block_end(input: &str, open: usize) -> usize {
    let mut depth = 1usize;
    let mut scan = CssScanState::default();
    for (offset, c) in input[open + 1..].char_indices() {
        let index = open + 1 + offset;
        let top = scan.push(c);
        if top && c == '{' {
            depth += 1;
        } else if top && c == '}' {
            depth -= 1;
            if depth == 0 {
                return index;
            }
        }
    }
    input.len()
}

fn split_commas(input: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut scan = CssScanState::default();
    for (index, c) in input.char_indices() {
        if scan.push(c) && c == ',' {
            result.push(&input[start..index]);
            start = index + 1;
        }
    }
    result.push(&input[start..]);
    result
}

fn parse_rules(
    input: &str,
    depth: usize,
    entries: &mut Vec<Entry>,
    rules: &mut usize,
    selectors: &mut usize,
) {
    let mut position = 0usize;
    while position < input.len() {
        position = skip_space(input, position);
        if position >= input.len() {
            break;
        }
        if input.as_bytes()[position] == b'}' {
            position += 1;
            continue;
        }
        if input.as_bytes()[position] == b'@' {
            let name_start = position + 1;
            let mut name_end = name_start;
            while input
                .as_bytes()
                .get(name_end)
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
            {
                name_end += 1;
            }
            let name = input[name_start..name_end].to_ascii_lowercase();
            let boundary = scan_structure(input, name_end);
            let prelude = input[name_end..boundary].trim();
            let delimiter = input.as_bytes().get(boundary).copied();
            if delimiter == Some(b';') || delimiter.is_none() {
                position = if delimiter == Some(b';') {
                    boundary + 1
                } else {
                    input.len()
                };
                continue;
            }
            if delimiter != Some(b'{') {
                position = boundary + 1;
                continue;
            }
            let end = block_end(input, boundary);
            let inner_end = if end < input.len() { end } else { input.len() };
            if name == "media" && depth < 4 && media_matches(prelude) {
                parse_rules(
                    &input[boundary + 1..inner_end],
                    depth + 1,
                    entries,
                    rules,
                    selectors,
                );
            }
            position = if end < input.len() {
                end + 1
            } else {
                input.len()
            };
            continue;
        }

        let open = scan_structure(input, position);
        if open >= input.len() || input.as_bytes()[open] != b'{' {
            position = open + 1;
            continue;
        }
        let selector_text = input[position..open].trim();
        let end = block_end(input, open);
        let inner_end = if end < input.len() { end } else { input.len() };
        let body = &input[open + 1..inner_end];
        if !selector_text.is_empty() && *rules < SHEET_RULE_LIMIT {
            *rules += 1;
            let declarations: Vec<_> = parse_declarations(body, true);
            if !declarations.is_empty() {
                let declarations: Rc<[Declaration]> = Rc::from(declarations);
                for selector_text in split_commas(selector_text) {
                    if *selectors >= SHEET_SELECTOR_LIMIT {
                        break;
                    }
                    *selectors += 1;
                    if let Some(selector) = parse_selector(selector_text.trim()) {
                        let order = entries.len();
                        entries.push(Entry {
                            selector,
                            declarations: declarations.clone(),
                            order,
                        });
                    }
                }
            }
        }
        position = if end < input.len() {
            end + 1
        } else {
            input.len()
        };
    }
}

fn css_ident(input: &str, start: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut position = start;
    while position < input.len() {
        let c = input[position..].chars().next()?;
        if c == '\\' {
            let escaped_start = position + 1;
            let escaped = input[escaped_start..].chars().next()?;
            if escaped.is_ascii_hexdigit() {
                return None;
            }
            out.push(escaped);
            position = escaped_start + escaped.len_utf8();
        } else if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii() {
            out.push(c);
            position += c.len_utf8();
        } else {
            break;
        }
    }
    (!out.is_empty() && position > start).then_some((out, position))
}

fn parse_compound(input: &str) -> Option<Compound> {
    let bytes = input.as_bytes();
    let mut compound = Compound::default();
    let mut position = 0;
    if bytes.get(position) == Some(&b'*') {
        compound.universal = true;
        position += 1;
    } else if bytes.get(position).is_some_and(|b| b.is_ascii_alphabetic()) {
        let (name, end) = css_ident(input, position)?;
        compound.type_name = Some(name.to_ascii_lowercase());
        position = end;
    }
    while position < bytes.len() {
        let marker = bytes[position];
        if marker != b'.' && marker != b'#' {
            return None;
        }
        let (name, end) = css_ident(input, position + 1)?;
        if marker == b'.' {
            compound.classes.push(name);
        } else if compound.id.is_none() {
            compound.id = Some(name);
        } else {
            return None;
        }
        position = end;
    }
    if compound.type_name.is_none()
        && !compound.universal
        && compound.id.is_none()
        && compound.classes.is_empty()
    {
        return None;
    }
    Some(compound)
}

fn parse_selector(input: &str) -> Option<Selector> {
    if input.len() > 512 {
        return None;
    }
    let bytes = input.as_bytes();
    let mut parts = Vec::new();
    let mut combinators = Vec::new();
    let mut position = 0usize;
    while position < bytes.len() {
        while bytes.get(position).is_some_and(u8::is_ascii_whitespace) {
            position += 1;
        }
        if position >= bytes.len() {
            break;
        }
        let start = position;
        let mut escaped = false;
        while position < bytes.len() {
            let byte = bytes[position];
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte.is_ascii_whitespace() || matches!(byte, b'>' | b'+' | b'~') {
                break;
            } else if matches!(byte, b'[' | b']' | b':' | b'(' | b')') {
                return None;
            }
            position += 1;
        }
        if start == position {
            return None;
        }
        parts.push(parse_compound(&input[start..position])?);
        if parts.len() > SELECTOR_COMPOUND_LIMIT {
            return None;
        }
        let mut spaced = false;
        while bytes.get(position).is_some_and(u8::is_ascii_whitespace) {
            spaced = true;
            position += 1;
        }
        if position >= bytes.len() {
            break;
        }
        if bytes[position] == b'+' || bytes[position] == b'~' {
            return None;
        }
        if bytes[position] == b'>' {
            combinators.push(Combinator::Child);
            position += 1;
        } else if spaced {
            combinators.push(Combinator::Descendant);
        } else {
            return None;
        }
    }
    if parts.is_empty() || combinators.len() + 1 != parts.len() {
        return None;
    }
    let mut specificity = (0, 0, 0);
    for part in &parts {
        specificity.0 += usize::from(part.id.is_some());
        specificity.1 += part.classes.len();
        specificity.2 += usize::from(part.type_name.is_some());
    }
    Some(Selector {
        parts,
        combinators,
        specificity,
    })
}

fn media_length(value: &str) -> Option<f64> {
    let value = value.trim();
    if value == "0" {
        return Some(0.0);
    }
    let split = value
        .char_indices()
        .find(|(_, c)| c.is_ascii_alphabetic())
        .map_or(value.len(), |(index, _)| index);
    let amount = value[..split].trim().parse::<f64>().ok()?;
    match value[split..].trim() {
        "px" => Some(amount),
        "em" | "rem" => Some(amount * 16.0),
        _ => None,
    }
}

fn media_comparison(left: f64, operator: &str, right: f64) -> bool {
    match operator {
        ">=" => left >= right,
        ">" => left > right,
        "<=" => left <= right,
        "<" => left < right,
        _ => false,
    }
}

fn media_range(feature: &str) -> Option<bool> {
    static WIDTH_FIRST: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^width\s*(>=|<=|>|<)\s*(\S+)$").unwrap());
    static LENGTH_FIRST: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(\S+)\s*(>=|<=|>|<)\s*width$").unwrap());
    static CHAIN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(\S+)\s*(>=|<=|>|<)\s*width\s*(>=|<=|>|<)\s*(\S+)$").unwrap()
    });
    if let Some(captures) = CHAIN.captures(feature) {
        let (Some(first), Some(second)) = (media_length(&captures[1]), media_length(&captures[4]))
        else {
            return Some(false);
        };
        return Some(
            media_comparison(first, &captures[2], DESKTOP_WIDTH)
                && media_comparison(DESKTOP_WIDTH, &captures[3], second),
        );
    }
    if let Some(captures) = WIDTH_FIRST.captures(feature) {
        return media_length(&captures[2])
            .map(|length| media_comparison(DESKTOP_WIDTH, &captures[1], length));
    }
    if let Some(captures) = LENGTH_FIRST.captures(feature) {
        return media_length(&captures[1])
            .map(|length| media_comparison(length, &captures[2], DESKTOP_WIDTH));
    }
    None
}

fn media_feature(feature: &str) -> bool {
    let feature = feature
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();
    if let Some(range) = media_range(feature) {
        return range;
    }
    if let Some((name, value)) = feature.split_once(':') {
        let name = name.trim();
        let Some(length) = media_length(value) else {
            return name == "prefers-color-scheme" && value.trim() == "light";
        };
        return match name {
            "min-width" | "min-device-width" => DESKTOP_WIDTH >= length,
            "max-width" | "max-device-width" => DESKTOP_WIDTH <= length,
            _ => false,
        };
    }
    let tokens: Vec<_> = feature.split_ascii_whitespace().collect();
    if tokens.len() == 3 && tokens[0] == "width" {
        let Some(length) = media_length(tokens[2]) else {
            return false;
        };
        return match tokens[1] {
            ">=" => DESKTOP_WIDTH >= length,
            ">" => DESKTOP_WIDTH > length,
            "<=" => DESKTOP_WIDTH <= length,
            "<" => DESKTOP_WIDTH < length,
            _ => false,
        };
    }
    if tokens.len() == 3 && tokens[2] == "width" {
        let Some(length) = media_length(tokens[0]) else {
            return false;
        };
        return match tokens[1] {
            "<=" => length <= DESKTOP_WIDTH,
            "<" => length < DESKTOP_WIDTH,
            ">=" => length >= DESKTOP_WIDTH,
            ">" => length > DESKTOP_WIDTH,
            _ => false,
        };
    }
    if tokens.len() == 5 && tokens[2] == "width" {
        let (Some(min), Some(max)) = (media_length(tokens[0]), media_length(tokens[4])) else {
            return false;
        };
        let lower = match tokens[1] {
            "<=" => min <= DESKTOP_WIDTH,
            "<" => min < DESKTOP_WIDTH,
            _ => return false,
        };
        let upper = match tokens[3] {
            "<=" => DESKTOP_WIDTH <= max,
            "<" => DESKTOP_WIDTH < max,
            _ => return false,
        };
        return lower && upper;
    }
    false
}

fn media_features(input: &str) -> Option<Vec<String>> {
    let mut result = Vec::new();
    let mut cursor = input.trim();
    while !cursor.is_empty() {
        if let Some(open) = cursor.find('(') {
            let prefix = cursor[..open].trim();
            if !prefix.is_empty() && prefix != "and" {
                return None;
            }
            let bytes = cursor.as_bytes();
            let mut level = 1;
            let mut index = open + 1;
            while index < bytes.len() && level > 0 {
                match bytes[index] {
                    b'(' => level += 1,
                    b')' => level -= 1,
                    _ => {}
                }
                index += 1;
            }
            if level != 0 {
                return None;
            }
            result.push(cursor[open..index].to_owned());
            cursor = cursor[index..].trim_start();
        } else {
            if !cursor.trim().is_empty() {
                return None;
            }
            break;
        }
    }
    Some(result)
}

fn media_one(query: &str) -> bool {
    let mut query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    if query.starts_with("not ") {
        return false;
    }
    if let Some(rest) = query.strip_prefix("only ") {
        query = rest.trim().into();
    }
    let implicit = query.starts_with('(');
    let (kind, rest) = if implicit {
        ("all", query.as_str())
    } else {
        let split = query.find(char::is_whitespace).unwrap_or(query.len());
        (&query[..split], query[split..].trim_start())
    };
    if !matches!(kind, "screen" | "all") {
        return false;
    }
    let rest = if implicit || rest.is_empty() {
        rest
    } else if let Some(rest) = rest.strip_prefix("and ") {
        rest
    } else {
        return false;
    };
    let Some(features) = media_features(rest) else {
        return false;
    };
    let matched = features.iter().all(|feature| media_feature(feature));
    matched
}

/// Evaluates a CSS media query for the desktop reading pane. Unsupported or malformed queries are treated as not matching.
pub fn media_matches(query: &str) -> bool {
    let query = query.trim();
    query.is_empty() || split_commas(query).iter().any(|part| media_one(part))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(path: &[&str]) -> Vec<ElementInfo> {
        path.iter()
            .map(|part| {
                let original = (*part).to_owned();
                let mut name = original.clone();
                let mut id = None;
                let mut classes = Vec::new();
                if let Some((before, after)) = original.split_once('#') {
                    name = before.to_owned();
                    id = Some(after.split('.').next().unwrap().to_owned());
                }
                let class_split = name.clone();
                if let Some((before, rest)) = class_split.split_once('.') {
                    name = before.to_owned();
                    classes = rest.split('.').map(str::to_owned).collect();
                }
                ElementInfo { name, id, classes }
            })
            .collect()
    }

    #[test]
    fn media_query_table() {
        for (query, expected) in [
            ("", true),
            ("screen", true),
            ("only screen", true),
            ("all", true),
            ("print", false),
            ("(min-width:480px)", true),
            ("(max-width:600px)", false),
            ("(max-width:768px)", false),
            ("(min-width:901px)", false),
            ("(prefers-color-scheme:light)", true),
            ("(prefers-color-scheme:dark)", false),
            ("(width >= 600px)", true),
            ("(width < 600px)", false),
            ("(400px <= width <= 700px)", false),
            ("(400px <= width <= 1000px)", true),
            ("(width>=600px)", true),
            ("(width<600px)", false),
            ("(400px<=width<=700px)", false),
            ("(400px<=width<=1000px)", true),
            ("screen and (min-width:480px)", true),
            ("print, screen", true),
            ("(unknown:1)", false),
            ("not screen", false),
            ("not print", false),
            ("screen and", false),
            ("(min-width:480px) and", false),
            ("screen (min-width:480px)", false),
        ] {
            assert_eq!(media_matches(query), expected, "{query}");
        }
    }

    #[test]
    fn selectors_match_and_backtrack() {
        let sheet = Sheet::parse(&["section#a .x > b c { color: red } u + .body .x { color: blue } a::before { color: green }".into()]);
        assert_eq!(sheet.entries.len(), 1);
        let budget = &mut MatchBudget::default();
        assert!(
            !sheet
                .matches(&info(&["section#a", "div.x", "b", "span", "c"]), budget)
                .normal
                .is_empty()
        );
    }

    #[test]
    fn parser_skips_bad_rules_at_rules_comments_and_escapes() {
        let sheet = Sheet::parse(&[
            r#"/* before */ @import "x"; @font-face{font-family:x;src:y} @supports (display:grid){.bad{color:blue}}
            .good{color:red;list-style-image:url(https://cdn.example.com/x.png)}
            .broken::before{color:blue}, .tail{color:green}
            .sm\:w{width:50%}
            .open{color:yellow"#
            .to_owned(),
        ]);
        assert_eq!(sheet.entries.len(), 4);
        assert_eq!(sheet.entries[0].declarations.len(), 1);
        assert_eq!(sheet.entries[0].declarations[0].key.as_ref(), "color");
        let escaped = ElementInfo {
            name: "div".into(),
            id: None,
            classes: vec!["sm:w".into()],
        };
        let matched = sheet.matches(&[escaped], &mut MatchBudget::default());
        assert!(
            matched
                .normal
                .iter()
                .any(|declaration| declaration.key.as_ref() == "width")
        );
    }

    #[test]
    fn newline_ends_a_bad_string_and_unicode_classes_match() {
        let sheet = Sheet::parse(&[".a{content:'abc
color:red}.gone{display:none}.größe{color:blue}"
            .to_owned()]);
        assert_eq!(sheet.entries.len(), 2);
        let unicode = ElementInfo {
            name: "div".into(),
            id: None,
            classes: vec!["größe".into()],
        };
        let matched = sheet.matches(&[unicode], &mut MatchBudget::default());
        assert!(
            matched
                .normal
                .iter()
                .any(|declaration| declaration.value.as_ref() == "blue")
        );
    }

    #[test]
    fn comma_members_drop_independently_and_strings_do_not_close_blocks() {
        let sheet = Sheet::parse(&[
            "a:hover, a { color: red } x[y], .keep { color: blue } .s::before{content:'}'} .after{color:green}".into(),
        ]);
        assert_eq!(sheet.entries.len(), 3);
        let path = vec![ElementInfo {
            name: "a".into(),
            id: None,
            classes: vec![],
        }];
        let matched = sheet.matches(&path, &mut MatchBudget::default());
        assert_eq!(matched.normal.len(), 1);
    }
}
