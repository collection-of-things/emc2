use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::compose_format::Styles;

#[derive(Clone, Copy)]
pub enum Movement {
    Left,
    Right,
    LineStart,
    LineEnd,
    Start,
    End,
}

#[derive(Default)]
pub struct ComposeText {
    pub text: String,
    anchor: usize,
    caret: usize,
    goal_column: Option<f32>,
    pub marked: Option<Range<usize>>,
    pub styles: Styles,
    original: Option<(String, usize, usize, Styles)>,
}

impl From<String> for ComposeText {
    fn from(text: String) -> Self {
        let end = text.len();
        Self {
            text,
            anchor: end,
            caret: end,
            goal_column: None,
            marked: None,
            styles: Styles::default(),
            original: None,
        }
    }
}

pub fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > utf16 {
            return index;
        }
    }
    text.len()
}

impl ComposeText {
    pub fn committed(&self) -> &str {
        self.original
            .as_ref()
            .map_or(&self.text, |(text, _, _, _)| text)
    }

    pub fn committed_styles(&self) -> &Styles {
        self.original
            .as_ref()
            .map_or(&self.styles, |(_, _, _, styles)| styles)
    }

    pub fn is_composing(&self) -> bool {
        self.original.is_some()
    }

    pub fn finish_composition(&mut self) {
        self.original = None;
        self.marked = None;
        self.place(self.caret, false);
    }

    pub fn finish_composition_on_blur(&mut self, ime_open: bool) -> bool {
        if !self.is_composing() {
            return false;
        }
        if !ime_open {
            self.cancel_composition();
            return false;
        }
        self.finish_composition();
        true
    }

    fn cancel_composition(&mut self) {
        if let Some((text, anchor, caret, styles)) = self.original.take() {
            self.text = text;
            self.anchor = anchor;
            self.caret = caret;
            self.styles = styles;
            self.marked = None;
            self.goal_column = None;
        }
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn reversed(&self) -> bool {
        self.caret < self.anchor
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub fn select_all(&mut self) {
        self.goal_column = None;
        self.anchor = 0;
        self.caret = self.text.len();
    }

    pub fn place(&mut self, offset: usize, extend: bool) {
        self.goal_column = None;
        self.place_at(offset, extend);
    }

    pub fn place_vertically(
        &mut self,
        column: f32,
        extend: bool,
        hit_test: impl FnOnce(f32) -> usize,
    ) {
        let goal = *self.goal_column.get_or_insert(column);
        self.place_at(hit_test(goal), extend);
    }

    fn place_at(&mut self, offset: usize, extend: bool) {
        let offset = offset.min(self.text.len());
        if offset == self.text.len() {
            self.caret = offset;
        } else {
            self.caret = self
                .text
                .grapheme_indices(true)
                .rev()
                .find_map(|(index, _)| (index <= offset).then_some(index))
                .unwrap_or(0);
        }
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn navigate(&mut self, movement: Movement, extend: bool) {
        let range = self.selection();
        let target = match movement {
            Movement::Left if !extend && !range.is_empty() => range.start,
            Movement::Right if !extend && !range.is_empty() => range.end,
            Movement::Left => self
                .text
                .grapheme_indices(true)
                .rev()
                .find_map(|(index, _)| (index < self.caret).then_some(index))
                .unwrap_or(0),
            Movement::Right => self
                .text
                .grapheme_indices(true)
                .find_map(|(index, _)| (index > self.caret).then_some(index))
                .unwrap_or(self.text.len()),
            Movement::LineStart => self.text[..self.caret].rfind('\n').map_or(0, |i| i + 1),
            Movement::LineEnd => self.text[self.caret..]
                .find('\n')
                .map_or(self.text.len(), |i| self.caret + i),
            Movement::Start => 0,
            Movement::End => self.text.len(),
        };
        self.place(target, extend);
    }

    pub fn from_utf16(&self, range: Range<usize>) -> Range<usize> {
        byte_offset(&self.text, range.start)..byte_offset(&self.text, range.end.max(range.start))
    }

    pub fn to_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.text[..range.start].encode_utf16().count()
            ..self.text[..range.end].encode_utf16().count()
    }

    /// Turns the line breaks of pasted text into spaces, for one-line names.
    pub fn join_lines(text: &str) -> String {
        text.replace("\r\n", " ").replace(['\r', '\n'], " ")
    }

    pub fn replace(
        &mut self,
        range: Option<Range<usize>>,
        input: &str,
        limit: usize,
        multiline: bool,
        composition: Option<Option<Range<usize>>>,
    ) {
        if input.is_empty() && self.is_composing() {
            self.cancel_composition();
            return;
        }
        if input.is_empty() && composition.is_some() {
            return;
        }
        let range = range
            .map(|range| self.from_utf16(range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        let capacity = limit
            .saturating_sub(self.text.chars().count() - self.text[range.clone()].chars().count());
        let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
        let filtered: String = normalized
            .chars()
            .filter(|c| !c.is_control() || multiline && *c == '\n')
            .collect();
        let mut remaining = capacity;
        let new_text: String = filtered
            .graphemes(true)
            .take_while(|part| {
                let count = part.chars().count();
                if count > remaining {
                    return false;
                }
                remaining -= count;
                true
            })
            .collect();
        if !input.is_empty() && new_text.is_empty() {
            return;
        }
        let start = range.start;
        let end = start + new_text.len();
        if composition.is_some() && !self.is_composing() {
            self.original = Some((
                self.text.clone(),
                self.anchor,
                self.caret,
                self.styles.clone(),
            ));
        } else if composition.is_none() {
            self.original = None;
        }
        let style_range = range.clone();
        self.text.replace_range(range, &new_text);
        self.styles.replace(style_range, new_text.len(), &self.text);
        self.goal_column = None;
        self.marked = (composition.is_some() && start != end).then_some(start..end);
        if let Some(Some(selection)) = composition {
            self.anchor = start + byte_offset(&new_text, selection.start);
            self.caret = start + byte_offset(&new_text, selection.end);
        } else if composition.is_some() {
            self.anchor = end;
            self.caret = end;
        } else {
            let boundary = self
                .text
                .grapheme_indices(true)
                .find_map(|(i, _)| (i >= end).then_some(i))
                .unwrap_or(self.text.len());
            self.place(boundary, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_text_is_replaced_only_when_valid_input_arrives() {
        let mut field = ComposeText::from("Original subject".to_owned());
        field.select_all();
        field.replace(None, "\n", 32, false, None);
        assert_eq!(field.text, "Original subject");
        field.replace(None, "New subject", 32, false, None);
        assert_eq!(field.text, "New subject");
        field.replace(None, "!", 32, false, None);
        assert_eq!(field.text, "New subject!");
    }

    #[test]
    fn grapheme_caret_and_shift_selection_do_not_split_accents_or_emoji() {
        let accent = "e\u{301}";
        let emoji = "👩‍💻";
        let mut field = ComposeText::from(format!("{accent}{emoji}x"));
        field.select_all();
        field.navigate(Movement::Left, false);
        assert_eq!(field.caret(), 0);
        field.navigate(Movement::Right, false);
        assert_eq!(field.caret(), accent.len());
        field.navigate(Movement::Right, true);
        assert_eq!(&field.text[field.selection()], emoji);
        field.navigate(Movement::Left, true);
        field.navigate(Movement::Left, true);
        assert!(field.reversed());
        assert_eq!(&field.text[field.selection()], accent);
        field.navigate(Movement::Right, false);
        field.place(1, false);
        assert_eq!(field.caret(), 0);
        field.navigate(Movement::Right, false);
        field.replace(None, "!", 32, false, None);
        assert_eq!(field.text, format!("{accent}!{emoji}x"));
        field.navigate(Movement::End, false);
        assert_eq!(field.caret(), field.text.len());
        field.navigate(Movement::Start, false);
        assert_eq!(field.caret(), 0);
    }

    #[test]
    fn line_and_document_navigation_distinguish_multiline_endpoints() {
        let mut field = ComposeText::from("one\ntwo\nthree".to_owned());
        field.place(5, false);
        field.navigate(Movement::LineEnd, true);
        assert_eq!(&field.text[field.selection()], "wo");
        field.navigate(Movement::LineStart, false);
        assert_eq!(field.caret(), 4);
        field.navigate(Movement::Start, true);
        assert_eq!(&field.text[field.selection()], "one\n");
    }

    #[test]
    fn ime_selection_is_utf16_relative_to_the_inserted_marked_text() {
        let mut field = ComposeText::from("é".to_owned());
        field.replace(None, "😀a", 10, false, Some(Some(2..3)));
        assert_eq!(field.marked.clone().map(|r| field.to_utf16(r)), Some(1..4));
        assert_eq!(&field.text[field.selection()], "a");
        field.replace(None, "界", 10, false, None);
        assert_eq!(field.text, "é界");
        assert!(field.marked.is_none());
        assert_eq!(field.to_utf16(field.selection()), 2..2);
    }

    #[test]
    fn draft_snapshot_excludes_only_live_ime_text() {
        let mut field = ComposeText::from("to@example.test".to_owned());
        field.place(3, false);
        field.replace(None, "候補", 32, false, Some(None));
        assert_eq!(field.committed(), "to@example.test");
        assert_eq!(field.text, "to@候補example.test");
        assert!(field.marked.is_some());
        field.replace(None, "例", 32, false, None);
        assert_eq!(field.committed(), "to@例example.test");
    }

    #[test]
    fn ime_preserves_the_replaced_selection_until_commit_or_cancellation() {
        let mut field = ComposeText::from("to@example.test".to_owned());
        field.place(3, false);
        field.place(10, true);
        field.replace(None, "候補", 32, false, Some(None));
        assert!(field.is_composing());
        assert_eq!(field.text, "to@候補.test");
        assert_eq!(field.committed(), "to@example.test");
        field.replace(None, "仮", 32, false, Some(None));
        assert_eq!(field.committed(), "to@example.test");
        field.replace(None, "", 32, false, None);
        assert!(!field.is_composing());
        assert_eq!(field.text, "to@example.test");
        assert_eq!(field.selection(), 3..10);
        field.replace(None, "候補", 32, false, Some(None));
        field.replace(None, "例", 32, false, None);
        assert!(!field.is_composing());
        assert_eq!(field.committed(), "to@例.test");
    }

    #[test]
    fn blur_commits_the_candidate_and_clears_the_marked_range() {
        let mut field = ComposeText::from("Subject".to_owned());
        field.select_all();
        field.replace(None, "候補", 32, false, Some(None));
        assert!(field.is_composing());
        assert!(field.finish_composition_on_blur(true));
        assert!(!field.is_composing());
        assert_eq!(field.marked, None);
        assert_eq!(field.text, "候補");
        assert_eq!(field.selection(), 6..6);
        assert_eq!(field.committed(), field.text);
        field.replace(None, "nihao", 32, false, Some(None));
        field.replace(None, "你好", 32, false, None);
        assert_eq!(field.committed(), "候補你好");
    }

    #[test]
    fn blur_drops_a_standalone_dead_key_without_requesting_native_termination() {
        for accent in ["´", "\u{301}", "`", "ˆ", "¨", "¸"] {
            let mut field = ComposeText::from("Subject".to_owned());
            field.select_all();
            field.replace(None, accent, 32, false, Some(None));
            assert!(field.is_composing());
            assert!(!field.finish_composition_on_blur(false));
            assert_eq!(field.committed(), "Subject");
            assert_eq!(field.selection(), 0..7);
            assert!(!field.is_composing());
        }
    }

    #[test]
    fn joining_lines_keeps_the_words_apart() {
        assert_eq!(
            ComposeText::join_lines("Launch\r\nplan\nfor\rspring"),
            "Launch plan for spring"
        );
    }

    #[test]
    fn blur_commits_a_dakuten_when_the_ime_is_open() {
        let mut field = ComposeText::default();
        field.replace(None, "゛", 32, false, Some(None));
        assert!(field.finish_composition_on_blur(true));
        assert_eq!(field.committed(), "゛");
        assert!(!field.is_composing());
    }

    #[test]
    fn vertical_selection_preserves_goal_across_a_short_line_and_resets_on_edit() {
        let mut field = ComposeText::from("abcde\nx\nabcde".to_owned());
        field.place(4, false);
        field.place_vertically(4., true, |column| 6 + (column as usize).min(1));
        assert_eq!(field.selection(), 4..7);
        field.place_vertically(1., true, |column| 8 + column as usize);
        assert_eq!(field.selection(), 4..12);
        field.navigate(Movement::Left, false);
        field.place_vertically(2., false, |column| 8 + column as usize);
        assert_eq!(field.caret(), 10);
        field.replace(None, "!", 32, true, None);
        field.place_vertically(3., false, |column| column as usize);
        assert_eq!(field.caret(), 3);
    }
}
