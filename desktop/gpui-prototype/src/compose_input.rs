use std::{ops::Range, time::Duration};

use emc2_gpui_prototype::{
    compose_format::{EditorLine, Format, Gutter},
    compose_text::{ComposeText, Movement},
};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, GlobalElementId, HighlightStyle,
    InspectorElementId, IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, StyledText, Task, TextLayout,
    UTF16Selection, UnderlineStyle, WeakEntity, Window, actions, div, fill, point, prelude::*, px,
    relative, rgb, size,
};

use crate::{Inbox, theme};

actions!(
    compose_input,
    [
        Left,
        Right,
        Up,
        Down,
        Home,
        End,
        DocumentStart,
        DocumentEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        SelectAll,
        Backspace,
        Delete,
        Copy,
        Cut,
        Paste,
        Newline,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let context = Some("ComposeInput");
    let directional = Some("ComposeInput && !CommandsInput");
    cx.bind_keys([
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("up", Up, directional),
        KeyBinding::new("down", Down, directional),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("ctrl-home", DocumentStart, context),
        KeyBinding::new("ctrl-end", DocumentEnd, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("shift-home", SelectHome, context),
        KeyBinding::new("shift-end", SelectEnd, context),
        KeyBinding::new("ctrl-shift-home", SelectDocumentStart, context),
        KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, context),
        KeyBinding::new("secondary-a", SelectAll, context),
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("secondary-c", Copy, context),
        KeyBinding::new("secondary-x", Cut, context),
        KeyBinding::new("secondary-v", Paste, context),
        KeyBinding::new("enter", Newline, Some("ComposeBody")),
    ]);
}

pub struct ComposeInput {
    owner: WeakEntity<Inbox>,
    pub focus: FocusHandle,
    index: usize,
    pub field: ComposeText,
    layout: Option<TextGeometry>,
    dragging: bool,
    caret_visible: bool,
    caret_blink: Option<Task<()>>,
}

impl ComposeInput {
    pub const SEARCH: usize = 5;
    pub const COMMANDS: usize = 6;
    pub const SCHEDULE: usize = 7;
    pub const QUICK_REPLY: usize = 8;
    pub fn new(owner: WeakEntity<Inbox>, focus: FocusHandle, index: usize) -> Self {
        Self {
            owner,
            focus,
            index,
            field: ComposeText::default(),
            layout: None,
            dragging: false,
            caret_visible: true,
            caret_blink: None,
        }
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.field = text.into();
        self.layout = None;
        self.dragging = false;
        self.reset_caret(cx);
        cx.notify();
    }

    fn blink_caret(&mut self, cx: &mut Context<Self>) {
        self.caret_visible = true;
        let executor = cx.background_executor().clone();
        self.caret_blink = Some(cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(500)).await;
                if this
                    .update(cx, |input, cx| {
                        input.caret_visible = !input.caret_visible;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn reset_caret(&mut self, cx: &mut Context<Self>) {
        self.caret_visible = true;
        if self.caret_blink.take().is_some() {
            self.blink_caret(cx);
        }
    }

    fn editable(&self, cx: &App) -> bool {
        if matches!(self.index, Self::SEARCH | Self::COMMANDS | Self::QUICK_REPLY) {
            return true;
        }
        self.owner
            .upgrade()
            .is_some_and(|owner| owner.read(cx).compose_editable())
    }

    pub(super) fn blur(&mut self, _window: &Window, cx: &mut Context<Self>) {
        self.caret_blink = None;
        self.caret_visible = true;
        if self.field.is_composing() {
            #[cfg(windows)]
            {
                use emc2_gpui_prototype::windows_ime::{cancel_on_blur, ime_is_open};
                use raw_window_handle::HasWindowHandle;

                let handle = HasWindowHandle::window_handle(_window).ok();
                if self
                    .field
                    .finish_composition_on_blur(handle.is_some_and(ime_is_open))
                    && let Some(handle) = handle
                {
                    cancel_on_blur(handle);
                }
            }
            #[cfg(not(windows))]
            self.field.finish_composition_on_blur(true);
            self.layout = None;
            cx.notify();
        }
    }

    fn private(&self, cx: &App) -> bool {
        self.owner
            .upgrade()
            .is_some_and(|owner| owner.read(cx).settings.privacy)
    }

    fn replace(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        composition: Option<Option<Range<usize>>>,
        cx: &mut Context<Self>,
    ) {
        if self.editable(cx) {
            let limit = match self.index {
                0 => 10_000,
                1 => 998,
                2 => 100_000,
                Self::SEARCH => 8192,
                _ => 10_000,
            };
            self.field
                .replace(
                    range,
                    text,
                    limit,
                    matches!(self.index, 2 | Self::QUICK_REPLY),
                    composition,
                );
            self.layout = None;
            self.reset_caret(cx);
            cx.notify();
        }
    }

    fn navigate(&mut self, movement: Movement, extend: bool, cx: &mut Context<Self>) {
        self.field.navigate(movement, extend);
        self.reset_caret(cx);
        cx.notify();
    }

    fn delete(&mut self, movement: Movement, cx: &mut Context<Self>) {
        if self.editable(cx) {
            if self.field.selection().is_empty() {
                self.field.navigate(movement, true);
            }
            self.replace(None, "", None, cx);
        }
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let range = self.field.selection();
        if !range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.field.text[range].to_owned()));
        }
    }

    fn index_at(&self, position: Point<Pixels>) -> Option<usize> {
        self.layout
            .as_ref()?
            .index_for_position(position)
            .map(|index| index.min(self.field.text.len()))
    }

    fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else { return };
        let Some((mut position, height)) = layout.position_for_index(self.field.caret()) else {
            return;
        };
        position.y += height * if down { 1.5 } else { -0.5 };
        let end = self.field.text.len();
        self.field
            .place_vertically(f32::from(position.x), extend, |goal| {
                position.x = px(goal);
                layout.index_for_position(position).unwrap_or(end)
            });
        self.reset_caret(cx);
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        self.dragging = true;
        let index = self
            .index_at(event.position)
            .unwrap_or(self.field.text.len());
        self.field.place(index, event.modifiers.shift);
        self.reset_caret(cx);
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging
            && let Some(index) = self.index_at(event.position)
        {
            self.field.place(index, true);
            cx.notify();
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }
}

impl EntityInputHandler for ComposeInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.field.from_utf16(range);
        *actual = Some(self.field.to_utf16(range.clone()));
        Some(self.field.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        ignore_disabled: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        (ignore_disabled || self.editable(cx)).then(|| UTF16Selection {
            range: self.field.to_utf16(self.field.selection()),
            reversed: self.field.reversed(),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.field
            .marked
            .clone()
            .map(|range| self.field.to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window) && self.field.is_composing() {
            self.field.finish_composition();
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        if range.is_none() && text.is_empty() && !self.field.is_composing() {
            return;
        }
        if self.focus.is_focused(window) {
            self.replace(range, text, None, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus.is_focused(window) {
            self.replace(range, text, Some(selection), cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let Some(layout) = &self.layout else {
            return Some(bounds);
        };
        let range = self.field.from_utf16(range);
        let (a, _) = layout.position_for_index(range.start)?;
        let (b, height) = layout.position_for_index(range.end)?;
        Some(Bounds::from_corners(
            point(a.x.min(b.x), a.y),
            point(a.x.max(b.x), b.y + height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.index_at(position)?;
        Some(self.field.to_utf16(index..index).start)
    }
}

impl Render for ComposeInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        macro_rules! navigation {
            ($action:ty, $movement:ident, $extend:expr) => {
                cx.listener(|input, _: &$action, _, cx| {
                    input.navigate(Movement::$movement, $extend, cx)
                })
            };
        }
        let private = self.private(cx);
        let mut highlights = Vec::new();
        let focused = self.focus.is_focused(window);
        // INFINITE means Windows' accessibility setting disables caret blinking.
        #[cfg(windows)]
        let blink_enabled =
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime() } != u32::MAX;
        #[cfg(not(windows))]
        let blink_enabled = true;
        if self.index == 2 && focused && !private && self.editable(cx) && blink_enabled {
            if self.caret_blink.is_none() {
                self.blink_caret(cx);
            }
        } else {
            self.caret_blink = None;
            self.caret_visible = true;
        }
        let selected = self.field.selection();
        if self.index == 2
            && !private
            && (!focused || selected.is_empty() && self.field.marked.is_none())
        {
            for (range, formats) in self.field.styles.marks(0..self.field.text.len()) {
                let mut mark = HighlightStyle::default();
                for format in formats {
                    match format {
                        Format::Bold => mark.font_weight = Some(gpui::FontWeight::BOLD),
                        Format::Italic => mark.font_style = Some(gpui::FontStyle::Italic),
                        Format::Underline | Format::Link => {
                            mark.underline = Some(UnderlineStyle {
                                color: Some(rgb(theme::palette().accent).into()),
                                thickness: px(1.),
                                wavy: false,
                            })
                        }
                        _ => continue,
                    }
                }
                highlights.push((range, mark));
            }
        }
        if !private && focused {
            if let Some(marked) = &self.field.marked {
                highlights.push((
                    marked.clone(),
                    HighlightStyle {
                        underline: Some(UnderlineStyle {
                            color: Some(rgb(theme::palette().accent).into()),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                ));
            } else if !selected.is_empty() {
                highlights.push((
                    selected.clone(),
                    HighlightStyle {
                        background_color: Some(rgb(theme::palette().text_selection).into()),
                        ..Default::default()
                    },
                ));
            }
        }
        let display = if private && !self.field.text.is_empty() {
            "••••••••".to_owned()
        } else {
            self.field.text.clone()
        };
        let hint = match self.index {
            Self::SEARCH => "Search all mail",
            Self::COMMANDS => "Search commands",
            Self::SCHEDULE => "YYYY-MM-DDTHH:MM",
            Self::QUICK_REPLY => "Write a reply…",
            _ => "",
        };
        let placeholder = !hint.is_empty() && display.is_empty();
        let display = if placeholder {
            hint.to_owned()
        } else {
            display
        };
        let (text, layout) = if !private && self.index == 2 && self.field.styles.has_blocks() {
            block_text(
                &display,
                self.field.styles.editor_lines(&display),
                &highlights,
            )
        } else {
            let text = StyledText::new(display).with_highlights(highlights);
            let layout = text.layout().clone();
            (text.into_any_element(), TextGeometry::Plain(layout))
        };
        let surface = InputSurface {
            input: cx.entity(),
            text: Some(text),
            layout,
            private,
        };
        div()
            .id("compose-input")
            .key_context(match self.index {
                Self::COMMANDS => "ComposeInput CommandsInput",
                2 | Self::QUICK_REPLY => "ComposeInput ComposeBody",
                _ => "ComposeInput",
            })
            .track_focus(&self.focus)
            .min_w_0()
            .cursor(CursorStyle::IBeam)
            .min_h(px(if self.index == 2 {
                theme::COMPOSE_BODY_MIN
            } else if self.index == Self::QUICK_REPLY {
                68.
            } else {
                theme::NAV_HEIGHT
            }))
            .rounded(px(theme::CONTROL_RADIUS))
            .px_2()
            .py_1()
            .border_1()
            .border_color(rgb(if self.index == 2 && focused {
                theme::palette().muted
            } else {
                theme::palette().control_border
            }))
            .bg(rgb(theme::palette().raised))
            .when(self.index == 2, |input| {
                input
                    .font_family(theme::UI_FONT)
                    .text_size(px(theme::MAIL_BODY_SIZE))
                    .line_height(relative(1.65))
                    .text_color(rgb(theme::palette().body_ink))
            })
            .when(
                matches!(self.index, 0 | 2)
                    && self.field.committed().trim().is_empty()
                    && self
                        .owner
                        .upgrade()
                        .is_some_and(|owner| owner.read(cx).compose_validation_failed()),
                |field| field.border_color(rgb(theme::palette().danger)),
            )
            .when(placeholder, |input| {
                input.text_color(rgb(theme::palette().muted))
            })
            .when(self.index == Self::SEARCH, |input| {
                input
                    .h(px(theme::HEADER_SEARCH_HEIGHT))
                    .py_0()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_color(if focused {
                        rgb(theme::palette().quiet_border).into()
                    } else {
                        gpui::transparent_black()
                    })
                    .bg(rgb(theme::palette().raised))
                    .hover(|field| field.bg(rgb(theme::palette().control_hover)))
            })
            .when(self.index == Self::QUICK_REPLY, |input| {
                input
                    .font_family(theme::UI_FONT)
                    .text_size(px(theme::MAIL_BODY_SIZE))
                    .line_height(relative(1.65))
                    .text_color(rgb(theme::palette().body_ink))
                    .border_color(gpui::transparent_black())
                    .bg(rgb(theme::palette().pane))
                    .px_2p5()
                    .py_2()
            })
            .when(self.index != 2 && self.index != Self::QUICK_REPLY, |input| {
                input.focus(theme::focus_ring)
            })
            .on_action(navigation!(Left, Left, false))
            .on_action(navigation!(Right, Right, false))
            .on_action(cx.listener(|input, _: &Up, _, cx| input.vertical(false, false, cx)))
            .on_action(cx.listener(|input, _: &Down, _, cx| input.vertical(true, false, cx)))
            .on_action(navigation!(Home, LineStart, false))
            .on_action(navigation!(End, LineEnd, false))
            .on_action(navigation!(DocumentStart, Start, false))
            .on_action(navigation!(DocumentEnd, End, false))
            .on_action(navigation!(SelectLeft, Left, true))
            .on_action(navigation!(SelectRight, Right, true))
            .on_action(cx.listener(|input, _: &SelectUp, _, cx| input.vertical(false, true, cx)))
            .on_action(cx.listener(|input, _: &SelectDown, _, cx| input.vertical(true, true, cx)))
            .on_action(navigation!(SelectHome, LineStart, true))
            .on_action(navigation!(SelectEnd, LineEnd, true))
            .on_action(navigation!(SelectDocumentStart, Start, true))
            .on_action(navigation!(SelectDocumentEnd, End, true))
            .on_action(cx.listener(|input, _: &SelectAll, _, cx| {
                input.field.select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|input, _: &Backspace, _, cx| input.delete(Movement::Left, cx)))
            .on_action(cx.listener(|input, _: &Delete, _, cx| input.delete(Movement::Right, cx)))
            .on_action(cx.listener(|input, _: &Copy, _, cx| input.copy(cx)))
            .on_action(cx.listener(|input, _: &Cut, _, cx| {
                input.copy(cx);
                if !input.field.selection().is_empty() {
                    input.replace(None, "", None, cx);
                }
            }))
            .on_action(cx.listener(|input, _: &Paste, window, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    input.replace_text_in_range(None, &text, window, cx);
                }
            }))
            .on_action(cx.listener(|input, _: &Newline, window, cx| {
                input.replace_text_in_range(None, "\n", window, cx)
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .map(|input| {
                if self.index == Self::SEARCH {
                    input
                        .child(theme::icon("search").text_color(rgb(theme::palette().muted)))
                        .child(div().flex_1().min_w_0().overflow_hidden().child(surface))
                        .child(
                            div()
                                .flex_none()
                                .px_1()
                                .rounded_sm()
                                .bg(rgb(theme::palette().pane))
                                .text_size(px(theme::PREVIEW_SIZE))
                                .text_color(rgb(theme::palette().muted))
                                .child("/"),
                        )
                } else {
                    input.child(surface)
                }
            })
    }
}

#[derive(Clone)]
enum TextGeometry {
    Plain(TextLayout),
    Blocks(Vec<(EditorLine, TextLayout)>),
}

impl TextGeometry {
    fn index_for_position(&self, position: Point<Pixels>) -> Option<usize> {
        let index = |layout: &TextLayout| {
            layout
                .index_for_position(position)
                .unwrap_or_else(|index| index)
        };
        match self {
            Self::Plain(layout) => Some(index(layout)),
            Self::Blocks(rows) => {
                let row = rows.partition_point(|(_, layout)| layout.bounds().top() <= position.y);
                let (line, layout) = rows.get(row.saturating_sub(1))?;
                Some(line.body_index(index(layout)))
            }
        }
    }

    fn position_for_index(&self, index: usize) -> Option<(Point<Pixels>, Pixels)> {
        let (layout, index) = match self {
            Self::Plain(layout) => (layout, index),
            Self::Blocks(rows) => {
                let row = rows
                    .partition_point(|(line, _)| line.range.start <= index)
                    .checked_sub(1)?;
                let (line, layout) = &rows[row];
                (layout, line.local_index(index)?)
            }
        };
        Some((layout.position_for_index(index)?, layout.line_height()))
    }
}

fn block_text(
    body: &str,
    lines: impl Iterator<Item = EditorLine>,
    highlights: &[(Range<usize>, HighlightStyle)],
) -> (AnyElement, TextGeometry) {
    let mut block = div().w_full().min_w_0().flex().flex_col();
    let mut layouts = Vec::new();
    for line in lines {
        let start = line.range.start;
        let end = line.range.end;
        let first = highlights.partition_point(|(range, _)| range.end <= start);
        let marks = highlights[first..]
            .iter()
            .take_while(|(range, _)| range.start < end)
            .filter_map(|(range, mark)| {
                let from = range.start.max(start);
                let to = range.end.min(end);
                (from < to).then(|| ((from - start)..(to - start), mark.clone()))
            });
        let text = StyledText::new(if start == end {
            " ".to_owned()
        } else {
            body[start..end].to_owned()
        })
        .with_highlights(marks);
        let layout = text.layout().clone();
        let mut row = div().w_full().min_w_0().flex().flex_none();
        match line.gutter {
            Some(Gutter::Quote) => {
                row = row
                    .border_l(px(theme::COMPOSE_QUOTE_BAR))
                    .border_color(rgb(theme::palette().rule))
                    .pl(px(theme::COMPOSE_QUOTE_PADDING));
            }
            Some(gutter @ (Gutter::Bullet | Gutter::Number(_))) => {
                let marker = match gutter {
                    Gutter::Bullet => "•".to_owned(),
                    Gutter::Number(number) => format!("{number}."),
                    Gutter::Quote => unreachable!(),
                };
                row = row.gap(px(theme::COMPOSE_LIST_GAP)).child(
                    div()
                        .flex_none()
                        .min_w(px(theme::COMPOSE_LIST_MARKER_MIN))
                        .text_align(gpui::TextAlign::Right)
                        .child(marker),
                );
            }
            None => {}
        }
        block = block.child(row.child(div().flex_1().min_w_0().child(text)));
        layouts.push((line, layout));
    }
    (block.into_any_element(), TextGeometry::Blocks(layouts))
}

struct InputSurface {
    input: Entity<ComposeInput>,
    text: Option<AnyElement>,
    layout: TextGeometry,
    private: bool,
}

impl IntoElement for InputSurface {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for InputSurface {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut text = self.text.take().unwrap();
        (text.request_layout(window, cx), text)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        text: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        text.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        text.paint(window, cx);
        let input = self.input.read(cx);
        let focus = input.focus.clone();
        if focus.is_focused(window) && input.editable(cx) {
            window.handle_input(
                &focus,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
            if !self.private
                && input.field.selection().is_empty()
                && (input.index != 2 || input.caret_visible)
                && let Some((origin, height)) = self.layout.position_for_index(input.field.caret())
            {
                window.paint_quad(fill(
                    Bounds::new(origin, size(px(1.5), height)),
                    rgb(if input.index == 2 {
                        theme::palette().body_ink
                    } else {
                        theme::palette().accent
                    }),
                ));
            }
        }
        self.input.update(cx, |input, _| {
            input.layout = (!self.private).then(|| self.layout.clone())
        });
    }
}
