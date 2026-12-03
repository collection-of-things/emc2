use std::ops::Range;

use emc2_gpui_prototype::compose_text::{ComposeText, Movement};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, GlobalElementId, HighlightStyle,
    InspectorElementId, IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, StyledText, TextLayout, UTF16Selection,
    UnderlineStyle, WeakEntity, Window, actions, div, fill, point, prelude::*, px, rgb, size,
};

use crate::{ACCENT, Inbox, RULE, theme};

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
        KeyBinding::new("ctrl-a", SelectAll, context),
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("ctrl-c", Copy, context),
        KeyBinding::new("ctrl-x", Cut, context),
        KeyBinding::new("ctrl-v", Paste, context),
        KeyBinding::new("enter", Newline, Some("ComposeBody")),
    ]);
}

pub struct ComposeInput {
    owner: WeakEntity<Inbox>,
    pub focus: FocusHandle,
    index: usize,
    pub field: ComposeText,
    layout: Option<TextLayout>,
    dragging: bool,
}

impl ComposeInput {
    pub const SEARCH: usize = 5;
    pub const COMMANDS: usize = 6;
    pub const SCHEDULE: usize = 7;
    pub fn new(owner: WeakEntity<Inbox>, focus: FocusHandle, index: usize) -> Self {
        Self {
            owner,
            focus,
            index,
            field: ComposeText::default(),
            layout: None,
            dragging: false,
        }
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.field = text.into();
        self.layout = None;
        self.dragging = false;
        cx.notify();
    }

    fn editable(&self, cx: &App) -> bool {
        if matches!(self.index, Self::SEARCH | Self::COMMANDS) {
            return true;
        }
        self.owner
            .upgrade()
            .is_some_and(|owner| owner.read(cx).compose_editable())
    }

    pub(super) fn blur(&mut self, _window: &Window, cx: &mut Context<Self>) {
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
                .replace(range, text, limit, self.index == 2, composition);
            self.layout = None;
            cx.notify();
        }
    }

    fn navigate(&mut self, movement: Movement, extend: bool, cx: &mut Context<Self>) {
        self.field.navigate(movement, extend);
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
        self.layout.as_ref().map(|layout| {
            layout
                .index_for_position(position)
                .unwrap_or_else(|index| index)
                .min(self.field.text.len())
        })
    }

    fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else { return };
        let Some(mut position) = layout.position_for_index(self.field.caret()) else {
            return;
        };
        let height = layout.line_height();
        position.y += height * if down { 1.5 } else { -0.5 };
        self.field
            .place_vertically(f32::from(position.x), extend, |goal| {
                position.x = px(goal);
                layout
                    .index_for_position(position)
                    .unwrap_or_else(|index| index)
            });
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        self.dragging = true;
        let index = self
            .index_at(event.position)
            .unwrap_or(self.field.text.len());
        self.field.place(index, event.modifiers.shift);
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
        let a = layout.position_for_index(range.start)?;
        let b = layout.position_for_index(range.end)?;
        Some(Bounds::from_corners(
            point(a.x.min(b.x), a.y),
            point(a.x.max(b.x), b.y + layout.line_height()),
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
        let selected = self.field.selection();
        if self.index == 2
            && !private
            && (!focused || selected.is_empty() && self.field.marked.is_none())
        {
            use emc2_gpui_prototype::compose_format::Format;
            for (range, formats) in self.field.styles.marks(0..self.field.text.len()) {
                let mut mark = HighlightStyle::default();
                for format in formats {
                    match format {
                        Format::Bold => mark.font_weight = Some(gpui::FontWeight::BOLD),
                        Format::Italic => mark.font_style = Some(gpui::FontStyle::Italic),
                        Format::Underline | Format::Link => {
                            mark.underline = Some(UnderlineStyle {
                                color: Some(rgb(ACCENT).into()),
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
                            color: Some(rgb(ACCENT).into()),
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
                        background_color: Some(rgb(theme::TEXT_SELECTION).into()),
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
            _ => "",
        };
        let placeholder = !hint.is_empty() && display.is_empty();
        let text = StyledText::new(if placeholder {
            hint.to_owned()
        } else {
            display
        })
        .with_highlights(highlights);
        let layout = text.layout().clone();
        div()
            .id("compose-input")
            .key_context(match self.index {
                Self::COMMANDS => "ComposeInput CommandsInput",
                2 => "ComposeInput ComposeBody",
                _ => "ComposeInput",
            })
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .min_h(px(if self.index == 2 {
                theme::COMPOSE_BODY_MIN
            } else {
                theme::NAV_HEIGHT
            }))
            .rounded(px(theme::CONTROL_RADIUS))
            .px_2()
            .py_1()
            .border_1()
            .border_color(rgb(RULE))
            .when(placeholder, |input| input.text_color(rgb(theme::MUTED)))
            .focus(|field| field.border_color(rgb(ACCENT)))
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
            .child(InputSurface {
                input: cx.entity(),
                text: Some(text),
                layout,
                private,
            })
    }
}

struct InputSurface {
    input: Entity<ComposeInput>,
    text: Option<StyledText>,
    layout: TextLayout,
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
        let mut text = self.text.take().unwrap().into_any_element();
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
                && let Some(origin) = self.layout.position_for_index(input.field.caret())
            {
                window.paint_quad(fill(
                    Bounds::new(origin, size(px(1.5), self.layout.line_height())),
                    rgb(ACCENT),
                ));
            }
        }
        self.input.update(cx, |input, _| {
            input.layout = (!self.private).then(|| self.layout.clone())
        });
    }
}
