//! Native inbox window for the Windows preview and memory comparison.
mod reader;

use std::env;

use emc2_gpui_prototype::mail::{Body, MailApi, Snapshot};
use gpui::{
    App, Application, Bounds, ClickEvent, Context, CursorStyle, Div, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, Pixels, ScrollStrategy, Styled, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
    uniform_list,
};

const BG: u32 = 0x0c0c0e;
const PANE: u32 = 0x111113;
const INK: u32 = 0xf5f5f7;
const MUTED: u32 = 0xa1a1aa;
const RULE: u32 = 0x2c2c30;
const SELECTED: u32 = 0x242428;
const ACCENT: u32 = 0x7aa2ff;

/// Owns one read-only inbox, its cursor, and at most one open message.
struct Inbox {
    api: MailApi,
    snapshot: Option<Snapshot>,
    rows: Vec<usize>,
    selected: usize,
    open: Option<usize>,
    body: Option<Body>,
    load_error: Option<String>,
    body_error: Option<String>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    list_width: Pixels,
    drag_start: Option<(Pixels, Pixels)>,
    body_request: u64,
    reported_ready: bool,
    reported_body: Option<u64>,
    automated: bool,
}

impl Inbox {
    /// Opens the window immediately and loads the real API snapshot off the UI thread.
    fn new(api: MailApi, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let automated = env::var_os("EMC2_PROTOTYPE_AUTOMATED").is_some();
        if automated {
            let command = cx.background_executor().spawn(async {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).is_ok() && line.trim() == "open"
            });
            cx.spawn(async move |this, cx| {
                if command.await {
                    this.update(cx, |inbox, cx| inbox.open_row(0, cx)).ok();
                }
            })
            .detach();
        }
        let worker_api = api.clone();
        let load = cx
            .background_executor()
            .spawn(async move { worker_api.snapshot() });
        cx.spawn(async move |this, cx| {
            let snapshot = load.await;
            this.update(cx, |inbox, cx| {
                match snapshot {
                    Ok(snapshot) => {
                        inbox.rows = (0..snapshot.messages.len())
                            .filter(|&index| snapshot.messages[index].in_primary_inbox())
                            .collect();
                        inbox
                            .rows
                            .sort_by_key(|&index| std::cmp::Reverse(snapshot.messages[index].date));
                        inbox.snapshot = Some(snapshot);
                    }
                    Err(error) => {
                        eprintln!("INBOX_ERROR {error}");
                        inbox.load_error = Some(error.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            api,
            snapshot: None,
            rows: Vec::new(),
            selected: 0,
            open: None,
            body: None,
            load_error: None,
            body_error: None,
            focus,
            scroll: UniformListScrollHandle::new(),
            list_width: px(550.),
            drag_start: None,
            body_request: 0,
            reported_ready: false,
            reported_body: None,
            automated,
        }
    }

    /// Fetches the selected message without changing its read state.
    fn open_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let Some(&index) = self.rows.get(row) else {
            return;
        };
        let mail = &snapshot.messages[index];
        let (id, account, version) = (
            mail.id.clone(),
            mail.account_id.clone(),
            mail.content_version.clone(),
        );
        self.selected = row;
        self.open = Some(row);
        self.body = None;
        self.body_error = None;
        self.body_request += 1;
        let request = self.body_request;
        let api = self.api.clone();
        let load = cx
            .background_executor()
            .spawn(async move { api.body(&id, &account, &version) });
        cx.spawn(async move |this, cx| {
            let body = load.await;
            this.update(cx, |inbox, cx| {
                if inbox.body_request != request || inbox.open != Some(row) {
                    return;
                }
                match body {
                    Ok(body) => inbox.body = Some(body),
                    Err(error) => {
                        eprintln!("READER_ERROR {error}");
                        inbox.body_error = Some(error.to_string())
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Keeps keyboard selection in the visible range and opens or closes the reader.
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.automated || self.rows.is_empty() || event.keystroke.modifiers.modified() {
            return;
        }
        let strategy = match event.keystroke.key.as_str() {
            "up" => {
                self.selected = self.selected.saturating_sub(1);
                ScrollStrategy::Top
            }
            "down" => {
                self.selected = (self.selected + 1).min(self.rows.len() - 1);
                ScrollStrategy::Bottom
            }
            "enter" => return self.open_row(self.selected, cx),
            "escape" => {
                self.open = None;
                self.body = None;
                return cx.notify();
            }
            _ => return,
        };
        self.scroll.scroll_to_item(self.selected, strategy);
        cx.notify();
    }

    /// Renders the visible rows for GPUI's virtual scrolling list.
    fn row(&self, row: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let message = &self
            .snapshot
            .as_ref()
            .expect("rows require a snapshot")
            .messages[self.rows[row]];
        let sender = message.sender.clone();
        let initial = sender.chars().next().unwrap_or(' ').to_string();
        let subject = message.subject.clone();
        let preview = message.preview.clone();
        div()
            .id(("message", row))
            .h(px(58.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(rgb(RULE))
            .cursor_pointer()
            .hover(|this| this.bg(rgb(0x1d1d20)))
            .when(self.selected == row, |this| this.bg(rgb(SELECTED)))
            .on_click(cx.listener(move |inbox, event: &ClickEvent, window, cx| {
                if inbox.automated {
                    return;
                }
                inbox.focus.focus(window);
                inbox.selected = row;
                if event.click_count() == 2 {
                    inbox.open_row(row, cx);
                } else {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .size(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(rgb(0x202841))
                    .text_color(rgb(ACCENT))
                    .child(initial),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_ellipsis()
                            .child(sender),
                    )
                    .child(div().text_ellipsis().child(subject))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .text_ellipsis()
                            .child(preview),
                    ),
            )
            .when(message.unread, |this| {
                this.child(
                    div()
                        .size(px(6.))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(ACCENT)),
                )
            })
    }

    /// Shows the current body or a loading or empty state.
    fn reader(&mut self, window: &mut Window) -> Div {
        let content = match (self.open, &self.snapshot) {
            (Some(row), Some(snapshot)) => {
                let message = &snapshot.messages[self.rows[row]];
                let content = self.body.as_ref().map(reader::content);
                if let Some((_, formatted)) = &content {
                    if self.reported_body != Some(self.body_request) {
                        self.reported_body = Some(self.body_request);
                        let id = message.id.clone();
                        let formatted = *formatted;
                        window
                            .on_next_frame(move |_, _| eprintln!("READER_READY {id} {formatted}"));
                    }
                }
                div()
                    .max_w(px(620.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(message.subject.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(message.sender.clone()),
                            )
                            .child(div().text_color(rgb(MUTED)).child(message.address.clone())),
                    )
                    .child(div().h(px(1.)).bg(rgb(RULE)))
                    .when_some(content, |this, (element, _)| this.child(element))
                    .when(self.body.is_none(), |this| {
                        this.child(
                            self.body_error
                                .clone()
                                .unwrap_or_else(|| "Loading message…".into()),
                        )
                    })
            }
            _ => div()
                .text_color(rgb(MUTED))
                .child("Open a message to read it here."),
        };
        div().flex_1().min_w_0().h_full().bg(rgb(PANE)).child(
            div()
                .id("reader")
                .size_full()
                .overflow_y_scroll()
                .p(px(26.))
                .child(content),
        )
    }
}

impl Render for Inbox {
    /// Lays out the source rail, virtual inbox, and resizable reading pane.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(snapshot) = &self.snapshot
            && !self.reported_ready
        {
            self.reported_ready = true;
            let (messages, rows) = (snapshot.messages.len(), self.rows.len());
            window.on_next_frame(move |window, _| {
                let viewport = window.viewport_size();
                eprintln!(
                    "INBOX_READY {messages} {rows} {} {}",
                    f32::from(viewport.width),
                    f32::from(viewport.height)
                );
            });
        }
        let sidebar = div()
            .w(px(200.))
            .flex_none()
            .h_full()
            .bg(rgb(PANE))
            .px_3()
            .py_4()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .mb_4()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Inbox prototype"),
            )
            .child(
                div()
                    .px_2()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(SELECTED))
                    .child("Primary"),
            )
            .child(
                div()
                    .px_2()
                    .pt_5()
                    .pb_1()
                    .text_color(rgb(MUTED))
                    .child("Accounts"),
            )
            .when_some(self.snapshot.as_ref(), |this, snapshot| {
                this.children(snapshot.accounts.iter().map(|account| {
                    let label = account.name.as_ref().unwrap_or(&account.email);
                    div().px_2().py_1().child(label.clone())
                }))
            });
        let list = div()
            .w(self.list_width)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(52.))
                    .flex_none()
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(rgb(RULE))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Primary"),
                    )
                    .when(self.snapshot.is_some(), |this| {
                        this.child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(format!("{} messages", self.rows.len())),
                        )
                    }),
            )
            .when(self.snapshot.is_none(), |this| {
                this.child(
                    div().p_4().child(
                        self.load_error
                            .clone()
                            .unwrap_or_else(|| "Loading inbox…".into()),
                    ),
                )
            })
            .when(self.snapshot.is_some(), |this| {
                this.child(
                    uniform_list(
                        "messages",
                        self.rows.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            range.map(|row| this.row(row, cx)).collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(self.scroll.clone())
                    .flex_1()
                    .min_h_0(),
                )
            });
        let splitter = div()
            .id("splitter")
            .w(px(5.))
            .h_full()
            .flex_none()
            .bg(rgb(RULE))
            .hover(|this| this.bg(rgb(ACCENT)))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|inbox, event: &gpui::MouseDownEvent, _, _| {
                    inbox.drag_start = Some((event.position.x, inbox.list_width));
                }),
            );

        div()
            .id("inbox")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(rgb(BG))
            .text_color(rgb(INK))
            .text_size(px(14.))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|inbox, _: &gpui::MouseUpEvent, _, _| {
                    inbox.drag_start = None;
                }),
            )
            .on_mouse_move(
                cx.listener(|inbox, event: &gpui::MouseMoveEvent, window, cx| {
                    if !event.dragging() {
                        inbox.drag_start = None;
                    } else if let Some((from, width)) = inbox.drag_start {
                        let max_width = (window.viewport_size().width - px(515.)).max(px(300.));
                        inbox.list_width =
                            (width + event.position.x - from).clamp(px(300.), max_width);
                        cx.notify();
                    }
                }),
            )
            .child(sidebar)
            .child(list)
            .child(splitter)
            .child(self.reader(window))
    }
}

/// Boots only when a launcher has provisioned an authenticated service.
fn main() {
    let api = match MailApi::from_launcher() {
        Ok(api) => api,
        Err(error) => {
            eprintln!("Start the GPUI window with its launcher. {error}");
            std::process::exit(1);
        }
    };
    let title =
        env::var("EMC2_PROTOTYPE_TITLE").unwrap_or_else(|_| "Emc² GPUI Inbox Prototype".into());
    Application::new().run(move |cx: &mut App| {
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Inbox::new(api, window, cx)),
        )
        .expect("open the Windows GPUI window");
    });
}
