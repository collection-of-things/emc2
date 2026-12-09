//! Native inbox window.
mod commands;
mod compose_input;
mod composer;
mod controls;
#[cfg(target_os = "linux")]
mod desktop_linux;
#[cfg(target_os = "linux")]
mod linux_icon;
#[cfg(target_os = "macos")]
mod macos_service;
mod reader;
mod sender_visual;
mod theme;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod window_close;
mod work_pages;

use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use emc2_gpui_prototype::{
    account::imap_setup,
    mail::{Account, Attachment, MailAction, MailApi, MailView, Snapshot, Summary, Undo},
    mail_date,
    preview::preview_text,
    reader_model::{Reader, ReaderSettings},
    settings_sections::{Group, Section},
    sidebar_layout::{Heading, SidebarLayout},
    updates::{self, UpdateChannel, UpdateCheck, UpdateStatus},
    workspace::WorkPage,
};
#[cfg(windows)]
use gpui::WindowControlArea;
use gpui::{
    App, Application, Bounds, ClickEvent, Context, CursorStyle, Div, FocusHandle, FontWeight,
    HighlightStyle, KeyDownEvent, MouseButton, Pixels, Rgba, ScrollStrategy, Styled, StyledText,
    TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, relative, rgb, rgba, size, uniform_list,
};

/// Owns one read-only inbox, its cursor, and at most one open message.
struct Inbox {
    api: MailApi,
    startup_warning: Option<&'static str>,
    snapshot: Option<Snapshot>,
    rows: Vec<usize>,
    list_rows: Vec<ListRow>,
    list_positions: Vec<usize>,
    selected: usize,
    open: Option<usize>,
    body: Option<Reader>,
    images: reader::ImageCache,
    logos: reader::ImageCache,
    logo_requested: HashSet<String>,
    logo_inflight: usize,
    hovered_row: Option<usize>,
    settings: ReaderSettings,
    preference: Option<PathBuf>,
    preference_error: bool,
    image_request: Arc<AtomicBool>,
    load_error: Option<String>,
    body_error: Option<String>,
    focus: FocusHandle,
    reader_toggles: [FocusHandle; 2],
    appearance_focus: FocusHandle,
    mail_control_focus: [FocusHandle; 8],
    account_fields: [FocusHandle; 7],
    account_buttons: [FocusHandle; 5],
    scroll: UniformListScrollHandle,
    list_width: Option<Pixels>,
    drag_start: Option<(Pixels, Pixels)>,
    body_request: u64,
    preview: bool,
    refresh_busy: bool,
    sync_pending: bool,
    status: Option<String>,
    setup: Option<AccountForm>,
    setup_pending: bool,
    view: MailView,
    action_pending: bool,
    undo: Option<Undo>,
    confirm_trash: Option<(String, String)>,
    composer: Option<composer::Composer>,
    compose_inputs: [gpui::Entity<compose_input::ComposeInput>; 5],
    compose_from_focus: FocusHandle,
    compose_close_focus: FocusHandle,
    reader_scroll: gpui::ScrollHandle,
    _compose_subscriptions: Vec<gpui::Subscription>,
    search_input: gpui::Entity<compose_input::ComposeInput>,
    commands: commands::Commands,
    schedule_input: gpui::Entity<compose_input::ComposeInput>,
    controls: controls::Controls,
    /// The sidebar account filter; `None` shows every account.
    account_filter: Option<String>,
    /// Draws the opened email on a light paper card in dark mode.
    paper: bool,
    paper_focus: FocusHandle,
    attachments: HashMap<String, AttachmentState>,
    /// The open Settings section; the working viewport shows Settings while set.
    settings_page: Option<Section>,
    /// The open workspace page; the working viewport shows it while set.
    work_page: Option<WorkPage>,
    work: work_pages::WorkState,
    sidebar: SidebarLayout,
    update_channel: UpdateChannel,
    update_status: UpdateStatus,
    update_request: u64,
    update_focus: [FocusHandle; 2],
    /// Settings gear, sidebar toggle, and the Settings account actions.
    rail_focus: [FocusHandle; 4],
}

enum AttachmentState {
    Saving,
    Saved(PathBuf),
    Failed,
}

enum ListRow {
    Date(time::Date),
    Mail(usize),
}

struct AccountForm {
    fields: [String; 7],
    last_field: usize,
}

fn control(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    control_base(id, label).hover(|button| {
        button
            .bg(rgb(theme::palette().selected))
            .text_color(rgb(theme::palette().ink))
    })
}

fn control_base(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .h(px(theme::CONTROL_HEIGHT))
        .flex()
        .items_center()
        .text_size(px(theme::LABEL_SIZE))
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .child(label)
}

fn download_dir() -> PathBuf {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|home| PathBuf::from(home).join("Downloads"))
        .filter(|path| path.is_dir())
        .unwrap_or_else(env::temp_dir)
}

/// File types a private save name may keep, since any other suffix could be private text.
const PRIVATE_SAVE_TYPES: &[&str] = &[
    "pdf", "txt", "csv", "rtf", "md", "html", "ics", "vcf", "eml", "doc", "docx", "xls", "xlsx",
    "ppt", "pptx", "odt", "ods", "odp", "pages", "numbers", "key", "png", "jpg", "jpeg", "gif",
    "webp", "heic", "svg", "bmp", "tif", "tiff", "mp3", "m4a", "wav", "mp4", "mov", "webm", "zip",
    "7z", "gz", "tar", "json", "xml",
];

/// Writes beside `path` first so a failed download never truncates the file it replaces.
fn write_download(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = path.with_file_name(format!(".{name}.{nonce}.part"));
    let result = fs::File::options()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| {
            // A replacement is never more readable than the file it replaces or a
            // fresh save, since the rename can also change the file's group.
            #[cfg(unix)]
            if let Ok(existing) = fs::metadata(path) {
                use std::os::unix::fs::PermissionsExt;
                let fresh = file.metadata()?.permissions().mode();
                file.set_permissions(fs::Permissions::from_mode(
                    fresh & existing.permissions().mode() & 0o777,
                ))?;
            }
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    #[cfg(windows)]
    if result.is_ok() {
        // The Internet-zone mark makes Windows warn before opening sender files.
        // Volumes without alternate data streams cannot hold it.
        let mut zone = path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        let _ = fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    result
}

fn sidebar_file(preference: &Path) -> PathBuf {
    preference.with_file_name("gpui-sidebar")
}

const SETTINGS_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘,"
} else {
    "Ctrl+,"
};

fn count_badge(count: usize) -> Div {
    div()
        .flex_none()
        .font_family(theme::META_FONT)
        .text_size(px(theme::META_SIZE))
        .text_color(rgb(theme::palette().muted))
        .child(count.to_string())
}

/// An on/off switch; the knob sits right and the track fills with the accent when on.
fn switch(id: &'static str, on: bool) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id))
        .flex_none()
        .w(px(theme::SWITCH_WIDTH))
        .h(px(theme::SWITCH_HEIGHT))
        .p(px(2.))
        .flex()
        .items_center()
        .when(on, |track| track.justify_end())
        .rounded_full()
        .bg(rgb(if on {
            palette.accent
        } else {
            palette.control_border
        }))
        .cursor_pointer()
        .tab_index(0)
        .border_1()
        .focus(theme::focus_ring)
        .child(div().size(px(16.)).rounded_full().bg(rgb(0xffffff)))
}

fn segment(id: &'static str, label: &'static str, active: bool) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id))
        .h(px(28.))
        .px_3()
        .flex()
        .items_center()
        .rounded(px(theme::CONTROL_RADIUS - 3.))
        .text_size(px(theme::LABEL_SIZE))
        .cursor_pointer()
        .tab_index(0)
        .border_1()
        .focus(theme::focus_ring)
        .when(active, |segment| {
            segment
                .bg(rgb(palette.raised))
                .text_color(rgb(palette.ink))
                .font_weight(FontWeight::MEDIUM)
                .shadow_sm()
        })
        .when(!active, |segment| {
            segment
                .text_color(rgb(palette.muted))
                .hover(|segment| segment.text_color(rgb(palette.ink)))
        })
        .child(label)
}

/// A bordered Settings card whose rows are separated by hairlines.
fn settings_card(rows: Vec<gpui::AnyElement>) -> Div {
    let palette = theme::palette();
    div()
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(theme::CONTROL_RADIUS + 2.))
        .border_1()
        .border_color(rgb(palette.rule))
        .bg(rgb(palette.raised))
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .w_full()
                .when(index > 0, |row| {
                    row.border_t_1().border_color(rgb(palette.rule))
                })
                .child(row)
        }))
}

fn setting_row(
    label: impl Into<gpui::SharedString>,
    detail: Option<gpui::SharedString>,
    control: impl IntoElement,
) -> gpui::AnyElement {
    let palette = theme::palette();
    div()
        .w_full()
        .min_h(px(52.))
        .px_4()
        .py_2()
        .flex()
        .items_center()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(px(theme::LABEL_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette.ink))
                        .child(label.into()),
                )
                .when_some(detail, |text, detail| {
                    text.child(
                        div()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child(detail),
                    )
                }),
        )
        .child(control)
        .into_any_element()
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn focused_control(
    id: &'static str,
    label: &'static str,
    focus: &FocusHandle,
) -> gpui::Stateful<Div> {
    control(id, label)
        .track_focus(focus)
        .focus(theme::focus_ring)
}

// Both sides grow together, so search stays centred on the window. Only the
// title side shrinks, after search reaches its minimum, so the trailing
// controls are never clipped.
fn header_side(basis: f32, shrink: f32) -> Div {
    let mut side = div()
        .flex_grow()
        .flex_basis(px(basis))
        .h_full()
        .flex()
        .items_center();
    side.style().flex_shrink = Some(shrink);
    side
}

/// A plain muted hint naming the key that activates a sidebar row.
fn shortcut_hint(key: gpui::SharedString) -> Div {
    div()
        .flex_none()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::META_FONT)
        .text_size(px(theme::META_SIZE))
        .text_color(rgb(theme::palette().muted))
        .child(key)
}

fn rail_control(id: &'static str, icon: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    rail_row(id, icon, label).hover(|row| row.bg(rgba(theme::palette().nav_selected)))
}

fn rail_row(id: &'static str, icon: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    control_base(id, "")
        .w_full()
        .h(px(theme::NAV_HEIGHT))
        .text_color(rgb(theme::palette().nav_ink))
        .gap_2()
        .child(theme::icon(icon).text_color(rgb(if id == "compose" {
            theme::palette().primary_ink
        } else {
            theme::palette().muted
        })))
        .child(div().flex_1().child(label))
}

#[derive(Clone, Copy)]
enum ActionKind {
    Primary,
    Secondary,
    Ghost,
}

/// A labelled form button: filled primary, outlined secondary or borderless ghost.
fn account_action(
    id: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    kind: ActionKind,
    enabled: bool,
) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    let (bg, ink, border, hover) = match kind {
        ActionKind::Primary => (
            Some(palette.primary),
            palette.primary_ink,
            None,
            palette.primary_hover,
        ),
        ActionKind::Secondary => (
            Some(palette.raised),
            palette.ink,
            Some(palette.control_border),
            palette.selected,
        ),
        ActionKind::Ghost => (None, palette.nav_ink, None, palette.selected),
    };
    div()
        .id(id)
        .h(px(theme::FIELD_HEIGHT))
        .px_4()
        .flex()
        .items_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(border.map_or(gpui::transparent_black(), |color| rgb(color).into()))
        .text_size(px(theme::LABEL_SIZE))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(ink))
        .when_some(bg, |button, bg| button.bg(rgb(bg)))
        .track_focus(focus)
        .focus(theme::focus_ring)
        .child(label)
        .map(|button| {
            if enabled {
                keep_pointer_focus(button)
                    .cursor_pointer()
                    .hover(move |button| button.bg(rgb(hover)))
            } else {
                button.opacity(0.55).cursor_default()
            }
        })
}

struct ControlTooltip(&'static str);

impl Render for ControlTooltip {
    /// GPUI places a tooltip's corner at the pointer, so the bubble is inset
    /// below it and clears the hovered control and its neighbours.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pt(px(theme::TOOLTIP_OFFSET)).child(
            theme::menu_shadow(div())
                .px_2()
                .py_1()
                .rounded(px(theme::TOOLTIP_RADIUS))
                .bg(rgb(theme::palette().raised))
                .text_color(rgb(theme::palette().ink))
                .text_size(px(theme::PREVIEW_SIZE))
                .whitespace_nowrap()
                .border_1()
                .border_color(rgb(theme::palette().quiet_border))
                .child(self.0),
        )
    }
}

/// Keeps keyboard focus where it was when a pointer presses the control, so a
/// mouse click does not leave the keyboard focus ring on it.
fn keep_pointer_focus<T: InteractiveElement>(element: T) -> T {
    element.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

fn icon_control(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
) -> gpui::Stateful<Div> {
    keep_pointer_focus(focused_control(id, "", focus))
        .p_0()
        .size(px(theme::ICON_CELL))
        .flex_none()
        .justify_center()
        .text_color(rgb(theme::palette().muted))
        .child(theme::icon(icon))
        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
}

fn toolbar_button(
    id: &'static str,
    label: &'static str,
    tooltip: &'static str,
    enabled: bool,
) -> gpui::Stateful<Div> {
    keep_pointer_focus(control_base(id, label))
        .focus(theme::focus_ring)
        .when(enabled, |button| {
            button.hover(|style| {
                style
                    .bg(rgb(theme::palette().control_hover))
                    .text_color(rgb(theme::palette().ink))
            })
        })
        .when(!enabled, |button| button.cursor_default())
        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(tooltip)).into())
}

/// Renders subject and preview as one ellipsized text. GPUI 0.2.2 truncates
/// using the base font, so the heavier subject weight is the base and the
/// preview is the lighter highlight; the cut then always fits on one line.
/// Normal white-space keeps the flexible full-width layout cache keyed on its
/// final width; split rows supply a definite width before using no-wrap.
fn subject_line(
    subject: &str,
    preview: &str,
    ink: Rgba,
    unread: bool,
    width: Option<Pixels>,
) -> Div {
    let subject = subject.trim();
    let text = if preview.is_empty() {
        subject.to_owned()
    } else {
        format!("{subject}  {preview}")
    };
    let preview_style = HighlightStyle {
        color: Some(rgb(theme::palette().muted).into()),
        font_weight: Some(FontWeight::NORMAL),
        ..Default::default()
    };
    let preview_run = (!preview.is_empty()).then(|| (subject.len()..text.len(), preview_style));
    div()
        .w_full()
        .min_w_0()
        .line_clamp(1)
        .when_some(width, |line, width| line.w(width).whitespace_nowrap())
        .text_ellipsis()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(ink)
        .font_weight(if unread {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .child(StyledText::new(text).with_highlights(preview_run))
}

fn toolbar_icon(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    enabled: bool,
) -> gpui::Stateful<Div> {
    toolbar_icon_with_color(
        id,
        icon,
        label,
        focus,
        enabled,
        if enabled {
            theme::palette().nav_ink
        } else {
            theme::palette().control_disabled
        },
    )
}

fn toolbar_toggle(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    active: bool,
) -> gpui::Stateful<Div> {
    toolbar_icon_with_color(
        id,
        icon,
        label,
        focus,
        true,
        if active {
            theme::palette().accent
        } else {
            theme::palette().nav_ink
        },
    )
    .when(active, |button| {
        button.bg(rgb(theme::palette().accent_wash))
    })
}

fn toolbar_icon_with_color(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
    enabled: bool,
    color: u32,
) -> gpui::Stateful<Div> {
    toolbar_button(id, "", label, enabled)
        .track_focus(focus)
        .p_0()
        .size(px(theme::ICON_CELL))
        .flex_none()
        .justify_center()
        .text_color(rgb(color))
        .child(theme::icon(icon).text_color(rgb(color)))
}

fn reader_icon(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    focus: &FocusHandle,
) -> gpui::Stateful<Div> {
    toolbar_icon(id, icon, label, focus, true)
}

#[cfg(windows)]
fn caption_button(
    id: &'static str,
    icon: &'static str,
    area: WindowControlArea,
) -> gpui::Stateful<Div> {
    let close = matches!(area, WindowControlArea::Close);
    div()
        .id(id)
        .group(id)
        .occlude()
        .window_control_area(area)
        .w(px(theme::CAPTION_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .hover(move |button| {
            button.bg(rgb(if close {
                theme::CAPTION_CLOSE_HOVER
            } else {
                theme::palette().control_hover
            }))
        })
        .child(
            theme::icon(icon)
                .size(px(16.))
                .text_color(rgb(theme::palette().ink))
                .group_hover(id, move |icon| {
                    icon.text_color(rgb(if close {
                        0xffffff
                    } else {
                        theme::palette().ink
                    }))
                }),
        )
}

impl AccountForm {
    fn new() -> Self {
        Self {
            fields: ["", "", "", "", "993", "", "465"].map(str::to_owned),
            last_field: 0,
        }
    }
}

impl Inbox {
    /// Opens the window immediately and loads the real API snapshot off the UI thread.
    fn new(
        api: MailApi,
        preference: Option<PathBuf>,
        startup_warning: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dark = match env::var("EMC2_GPUI_APPEARANCE").as_deref() {
            Ok("dark") => true,
            Ok("light") => false,
            _ => matches!(
                window.appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            ),
        };
        theme::set_dark(dark);
        #[cfg(windows)]
        {
            use raw_window_handle::HasWindowHandle;
            if let Ok(handle) = window.window_handle() {
                emc2_gpui_prototype::windows_ime::install_ime_on_key(handle);
                emc2_gpui_prototype::windows_frame::extend_client_area(handle);
            }
        }
        let focus = cx.focus_handle().tab_stop(true);
        focus.focus(window);
        let mut compose_subscriptions = Vec::new();
        let compose_inputs = std::array::from_fn(|index| {
            let field = cx.focus_handle().tab_stop(true);
            let owner = cx.weak_entity();
            let input = cx.new(|_| compose_input::ComposeInput::new(owner, field.clone(), index));
            compose_subscriptions.push(cx.on_focus(&field, window, move |inbox, _, cx| {
                inbox.compose_field_focused(index);
                cx.notify();
            }));
            compose_subscriptions.push(cx.on_blur(&field, window, move |inbox, window, cx| {
                inbox.compose_inputs[index].update(cx, |input, cx| input.blur(window, cx));
            }));
            compose_subscriptions.push(cx.observe(&input, |_, _, cx| cx.notify()));
            input
        });
        let search_focus = cx.focus_handle().tab_stop(true);
        let owner = cx.weak_entity();
        let search_input = cx.new(|_| {
            compose_input::ComposeInput::new(
                owner.clone(),
                search_focus.clone(),
                compose_input::ComposeInput::SEARCH,
            )
        });
        compose_subscriptions.push(cx.observe(&search_input, |inbox, input, cx| {
            let input = input.read(cx);
            if !input.field.is_composing() {
                inbox.search(input.field.committed().trim().to_owned(), cx);
            }
        }));
        compose_subscriptions.push(cx.on_blur(&search_focus, window, |inbox, window, cx| {
            inbox
                .search_input
                .update(cx, |input, cx| input.blur(window, cx));
        }));
        let schedule_focus = cx.focus_handle().tab_stop(true);
        let schedule_input = cx.new(|_| {
            compose_input::ComposeInput::new(
                owner.clone(),
                schedule_focus.clone(),
                compose_input::ComposeInput::SCHEDULE,
            )
        });
        compose_subscriptions.push(cx.observe(&schedule_input, |_, _, cx| cx.notify()));
        compose_subscriptions.push(cx.on_blur(&schedule_focus, window, |inbox, window, cx| {
            inbox
                .schedule_input
                .update(cx, |input, cx| input.blur(window, cx));
        }));
        let (commands, command_subscriptions) = commands::Commands::new(owner, window, cx);
        compose_subscriptions.extend(command_subscriptions);
        let preview = preference.is_some();
        if preview {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                loop {
                    executor.timer(Duration::from_secs(2)).await;
                    if this.update(cx, |inbox, cx| inbox.refresh(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let saved_images = preference
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .is_none_or(|value| value != "off");
        let sidebar = preference
            .as_deref()
            .and_then(|path| fs::read_to_string(sidebar_file(path)).ok())
            .map(|text| SidebarLayout::parse(&text))
            .unwrap_or_default();
        let update_channel = updates::load_channel(preference.as_deref());
        let worker_api = api.clone();
        let load = cx
            .background_executor()
            .spawn(async move { worker_api.snapshot() });
        cx.spawn(async move |this, cx| {
            let snapshot = load.await;
            this.update(cx, |inbox, cx| {
                match snapshot {
                    Ok(snapshot) => {
                        inbox.apply_snapshot(snapshot, cx);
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
            startup_warning,
            snapshot: None,
            rows: Vec::new(),
            list_rows: Vec::new(),
            list_positions: Vec::new(),
            selected: 0,
            open: None,
            body: None,
            images: Default::default(),
            logos: Default::default(),
            logo_requested: Default::default(),
            logo_inflight: 0,
            hovered_row: None,
            settings: ReaderSettings::new(saved_images),
            preference,
            preference_error: false,
            image_request: Default::default(),
            load_error: None,
            body_error: None,
            focus,
            reader_toggles: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            appearance_focus: cx.focus_handle().tab_stop(true),
            mail_control_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            account_fields: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            account_buttons: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            scroll: UniformListScrollHandle::new(),
            list_width: None,
            drag_start: None,
            body_request: 0,
            preview,
            refresh_busy: false,
            sync_pending: false,
            status: None,
            setup: None,
            setup_pending: false,
            view: MailView::Primary,
            action_pending: false,
            undo: None,
            confirm_trash: None,
            composer: None,
            compose_inputs,
            compose_from_focus: cx.focus_handle().tab_stop(true),
            compose_close_focus: cx.focus_handle().tab_stop(true),
            reader_scroll: gpui::ScrollHandle::new(),
            _compose_subscriptions: compose_subscriptions,
            search_input,
            commands,
            schedule_input,
            controls: controls::Controls::new(cx),
            account_filter: None,
            paper: false,
            paper_focus: cx.focus_handle().tab_stop(true),
            attachments: HashMap::new(),
            settings_page: None,
            work_page: None,
            work: work_pages::WorkState::new(now_millis()),
            sidebar,
            update_channel,
            update_status: UpdateStatus::Idle,
            update_request: 0,
            update_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            rail_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        }
    }

    fn apply_snapshot(&mut self, next: Snapshot, cx: &mut Context<Self>) {
        let (selected, opened) = self.row_identities();
        let mail_changed = self
            .snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.mail_cursor != next.mail_cursor);
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.merge(next);
        } else {
            self.snapshot = Some(next);
        }
        self.rebuild_rows(selected, opened, cx);
        if mail_changed {
            self.refresh_search(cx);
        }
    }

    fn row_identities(&self) -> (Option<(String, String)>, Option<(String, String)>) {
        let identity = |row: usize| {
            self.rows
                .get(row)
                .and_then(|&index| self.snapshot.as_ref()?.messages.get(index))
                .map(|mail| (mail.id.clone(), mail.content_version.clone()))
        };
        (identity(self.selected), self.open.and_then(identity))
    }

    fn rebuild_rows(
        &mut self,
        selected: Option<(String, String)>,
        opened: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if self
            .account_filter
            .as_ref()
            .is_some_and(|id| !snapshot.accounts.iter().any(|account| &account.id == id))
        {
            self.account_filter = None;
        }
        let snapshot = self.snapshot.as_ref().unwrap();
        let now = now_millis();
        let waiting: HashSet<usize> = snapshot
            .reply_reminders
            .iter()
            .filter(|reminder| reminder.waiting())
            .filter_map(|reminder| reminder.source_in(&snapshot.messages))
            .collect();
        self.rows = (0..snapshot.messages.len())
            .filter(|&index| {
                let mail = &snapshot.messages[index];
                self.in_account_scope(mail)
                    && if self.view == MailView::Waiting {
                        waiting.contains(&index)
                            && self.controls.includes(MailView::Cached, mail, now)
                    } else {
                        self.controls.includes(self.view, mail, now)
                    }
            })
            .collect();
        self.rows.sort_by(|&a, &b| {
            let (a, b) = (&snapshot.messages[a], &snapshot.messages[b]);
            self.controls.compare(a, b)
        });
        self.rebuild_list_rows();
        let snapshot = self.snapshot.as_ref().unwrap();
        let row_for = |id: &str| {
            self.rows
                .iter()
                .position(|&index| snapshot.messages[index].id == id)
        };
        self.selected = selected
            .and_then(|(id, _)| row_for(&id))
            .unwrap_or(self.selected.min(self.rows.len().saturating_sub(1)));
        if let Some((id, version)) = opened {
            if let Some(row) = row_for(&id) {
                if self.open != Some(row) && self.body.is_none()
                    || snapshot.messages[self.rows[row]].content_version != version
                {
                    self.open_row(row, cx);
                } else {
                    self.open = Some(row);
                }
            } else {
                self.close_reader();
            }
        }
    }

    fn in_account_scope(&self, mail: &Summary) -> bool {
        self.account_filter
            .as_ref()
            .is_none_or(|id| &mail.account_id == id)
    }

    /// Accounts as the sidebar lists them, one row per address.
    fn rail_accounts(&self) -> Vec<&Account> {
        let mut seen = HashSet::new();
        self.snapshot
            .iter()
            .flat_map(|state| &state.accounts)
            .filter(|account| seen.insert(account.email.trim().to_ascii_lowercase()))
            .collect()
    }

    fn set_account_filter(&mut self, filter: Option<String>, cx: &mut Context<Self>) {
        if self.account_filter != filter {
            self.account_filter = filter;
            self.controls.clear_checked();
            self.display_view(self.view, cx);
        }
    }

    fn save_sidebar(&self) {
        if let Some(path) = &self.preference {
            // The layout still applies for this session when it cannot be saved.
            let _ = path
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(sidebar_file(path), self.sidebar.serialize()));
        }
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar.open = !self.sidebar.open;
        self.save_sidebar();
        cx.notify();
    }

    fn toggle_fold(&mut self, heading: Heading, cx: &mut Context<Self>) {
        self.sidebar.toggle_fold(heading);
        self.save_sidebar();
        cx.notify();
    }

    /// Whether the working viewport shows mail rather than Settings or a workspace page.
    fn mail_page(&self) -> bool {
        self.settings_page.is_none() && self.work_page.is_none()
    }

    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_page.take().is_none() {
            self.settings_page = Some(Section::Accounts);
            self.work_page = None;
            self.confirm_trash = None;
        }
        self.focus.focus(window);
        cx.notify();
    }

    fn show_account_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.setup_pending && self.composer.is_none() {
            self.settings_page = None;
            self.work_page = None;
            self.setup = Some(AccountForm::new());
            self.status = None;
            self.account_fields[0].focus(window);
        }
        cx.notify();
    }

    fn page_title(&self) -> &'static str {
        if self.settings_page.is_some() {
            "Settings"
        } else if let Some(page) = self.work_page {
            page.label()
        } else if self.setup.is_some() {
            "Add account"
        } else if self.view.inbox_tab().is_some() {
            "Inbox"
        } else {
            self.view.label()
        }
    }

    fn account_label(&self, index: usize, account: &Account) -> String {
        if self.settings.privacy {
            format!("Account {}", index + 1)
        } else {
            account.name.as_ref().unwrap_or(&account.email).clone()
        }
    }

    fn activate_account_filter(
        &mut self,
        filter: Option<String>,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_account_filter(filter, cx);
        if matches!(event, ClickEvent::Mouse(_)) && self.composer.is_none() && self.setup.is_none()
        {
            self.focus.focus(window);
        }
    }

    fn close_reader(&mut self) {
        self.open = None;
        self.body = None;
        self.paper = false;
        self.attachments.clear();
        self.image_request.store(true, Ordering::Relaxed);
        self.images.clear();
        self.confirm_trash = None;
    }

    fn rebuild_list_rows(&mut self) {
        self.list_rows.clear();
        self.list_positions.clear();
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let mut previous_day = None;
        for (row, &index) in self.rows.iter().enumerate() {
            if !self.settings.privacy {
                let day = mail_date::day(snapshot.messages[index].date);
                if previous_day != Some(day) {
                    self.list_rows.push(ListRow::Date(day));
                    previous_day = Some(day);
                }
            }
            self.list_positions.push(self.list_rows.len());
            self.list_rows.push(ListRow::Mail(row));
        }
    }

    fn reveal_mail_row(&self, row: usize, strategy: ScrollStrategy) {
        if let Some(&position) = self.list_positions.get(row) {
            self.scroll.scroll_to_item(position, strategy);
        }
    }

    fn switch_view(&mut self, view: MailView, cx: &mut Context<Self>) {
        self.controls.visit(view);
        self.display_view(view, cx);
    }

    fn display_view(&mut self, view: MailView, cx: &mut Context<Self>) {
        self.settings_page = None;
        self.work_page = None;
        self.close_reader();
        self.selected = 0;
        self.view = view;
        if let Some(snapshot) = self.snapshot.take() {
            self.rows.clear();
            self.apply_snapshot(snapshot, cx);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn activate_mail_view(
        &mut self,
        view: MailView,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view != view || !self.mail_page() {
            self.switch_view(view, cx);
            if matches!(event, ClickEvent::Mouse(_))
                && self.composer.is_none()
                && self.setup.is_none()
            {
                self.focus.focus(window);
            }
        }
    }

    fn selected_mail(&self) -> Option<&Summary> {
        self.snapshot
            .as_ref()?
            .messages
            .get(*self.rows.get(self.selected)?)
    }

    fn trash_armed(&self, mail: &Summary) -> bool {
        self.confirm_trash
            .as_ref()
            .is_some_and(|(id, account)| id == &mail.id && account == &mail.account_id)
    }

    fn act(&mut self, action: MailAction, cx: &mut Context<Self>) {
        self.act_on(self.selected, action, cx);
    }

    fn act_on(&mut self, row: usize, action: MailAction, cx: &mut Context<Self>) {
        if !self.preview || self.action_pending {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if snapshot.syncing || self.sync_pending {
            return;
        }
        let Some(mail) = self
            .rows
            .get(row)
            .and_then(|&index| snapshot.messages.get(index))
        else {
            return;
        };
        if !self.view.allows(mail, action, now_millis()) {
            return;
        }
        let id = mail.id.clone();
        let account_id = mail.account_id.clone();
        if matches!(action, MailAction::Trash) && !self.trash_armed(mail) {
            return;
        }
        self.confirm_trash = None;
        let csrf = snapshot.csrf.clone();
        let api = self.api.clone();
        self.action_pending = true;
        let work = cx
            .background_executor()
            .spawn(async move { api.act(&csrf, &id, &account_id, action) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.action_pending = false;
                inbox.status = Some(match result {
                    Ok(receipt) => {
                        if receipt.undo.is_some() {
                            inbox.undo = receipt.undo;
                        }
                        "Mail action saved.".into()
                    }
                    Err(error) => format!("Mail action not confirmed: {error}"),
                });
                inbox.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn undo_action(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if self.action_pending || snapshot.syncing || self.sync_pending {
            return;
        }
        let Some(undo) = self.undo.take() else {
            return;
        };
        let csrf = snapshot.csrf.clone();
        let api = self.api.clone();
        self.action_pending = true;
        let work = cx
            .background_executor()
            .spawn(async move { api.undo(&csrf, &undo) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.action_pending = false;
                inbox.status = Some(match result {
                    Ok(()) => "Mail action undone.".into(),
                    Err(error) => format!("Undo not confirmed: {error}"),
                });
                inbox.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn mail_controls(&self, reader: bool, cx: &mut Context<Self>) -> Div {
        let action_icon = if reader { reader_icon } else { icon_control };
        // Reader icons sit edge to edge so the toolbar fits READER_MIN.
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .when(!reader, |bar| bar.gap_1());
        if reader {
            bar = bar.child(
                reader_icon(
                    "reader-back",
                    "back",
                    "Back to list",
                    &self.mail_control_focus[7],
                )
                .on_click(cx.listener(|inbox, _, window, cx| {
                    inbox.close_reader();
                    inbox.reveal_mail_row(inbox.selected, ScrollStrategy::Center);
                    inbox.focus.focus(window);
                    cx.notify();
                })),
            );
        }
        if let Some(snapshot) = &self.snapshot {
            if self.action_pending || snapshot.syncing || self.sync_pending {
                return bar
                    .text_color(rgb(theme::palette().muted))
                    .child(if self.action_pending {
                        "Saving mail action…"
                    } else {
                        "Syncing…"
                    });
            }
            if let Some(mail) = self.selected_mail() {
                let actions = [
                    (
                        "read",
                        if mail.unread {
                            "Mark read"
                        } else {
                            "Mark unread"
                        },
                        if mail.unread {
                            MailAction::Read
                        } else {
                            MailAction::Unread
                        },
                    ),
                    (
                        "done",
                        if mail.archived {
                            "Move to Inbox"
                        } else {
                            "Done"
                        },
                        if mail.archived {
                            MailAction::Inbox
                        } else {
                            MailAction::Archive
                        },
                    ),
                    (
                        "snooze",
                        if self.view == MailView::Snoozed {
                            "Unsnooze"
                        } else {
                            "Snooze 1 hour"
                        },
                        if self.view == MailView::Snoozed {
                            MailAction::Unsnooze
                        } else {
                            MailAction::Snooze { until: 0 }
                        },
                    ),
                ];
                for (index, (id, label, action)) in actions.into_iter().enumerate() {
                    if !self.view.allows(mail, action, now_millis()) {
                        continue;
                    }
                    let icon = match id {
                        "done" if mail.archived => "inbox",
                        "done" => "done",
                        "snooze" => "snooze",
                        _ => "read",
                    };
                    bar = bar.child(
                        action_icon(id, icon, label, &self.mail_control_focus[index]).on_click(
                            cx.listener(move |inbox, _, window, cx| {
                                inbox.focus.focus(window);
                                let action = if id == "snooze"
                                    && matches!(action, MailAction::Snooze { .. })
                                {
                                    MailAction::Snooze {
                                        until: now_millis() + 3_600_000,
                                    }
                                } else {
                                    action
                                };
                                inbox.act(action, cx);
                            }),
                        ),
                    );
                }
                bar = bar.child(
                    action_icon(
                        "trash",
                        "trash",
                        "Move to Trash",
                        &self.mail_control_focus[3],
                    )
                    .on_click(cx.listener(|inbox, _, window, cx| {
                        inbox.confirm_trash = inbox
                            .selected_mail()
                            .map(|mail| (mail.id.clone(), mail.account_id.clone()));
                        inbox.mail_control_focus[5].focus(window);
                        cx.notify();
                    })),
                );
            }
        }
        bar.when(self.undo.is_some(), |bar| {
            bar.child(self.undo_control(reader, cx))
        })
    }

    fn undo_control(&self, reader: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let action_icon = if reader { reader_icon } else { icon_control };
        action_icon("undo", "undo", "Undo", &self.mail_control_focus[6]).on_click(cx.listener(
            |inbox, _, window, cx| {
                inbox.focus.focus(window);
                inbox.undo_action(cx);
            },
        ))
    }

    fn dismiss_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let batch = self.batch_trash();
        self.clear_batch_trash();
        self.confirm_trash = None;
        if batch {
            self.focus.focus(window);
        } else {
            self.mail_control_focus[3].focus(window);
        }
        cx.notify();
    }

    fn trash_modal(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        div().id("trash-overlay").absolute().inset_0().occlude()
            .bg(gpui::rgba(theme::BACKDROP)).flex().items_center().justify_center()
            .child(div().w(px(theme::TRASH_DIALOG_WIDTH)).max_w(relative(0.9))
                .rounded(px(theme::DIALOG_RADIUS)).border_1().border_color(rgb(theme::palette().rule))
                .bg(rgb(theme::palette().pane)).p_4().flex().flex_col().gap_3().map(theme::menu_shadow)
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Move to Trash"))
                .child(div().text_color(rgb(theme::palette().muted)).child(
                    if self.batch_trash() {
                        "Move the selected emails to their provider’s Trash? This does not permanently delete them."
                    } else {
                        "Move this email to your provider’s Trash? It will be removed from this view. This does not permanently delete it."
                    }
                ))
                .child(div().flex().justify_between().gap_2()
                    .child(focused_control("cancel-trash", "Cancel", &self.mail_control_focus[5])
                        .on_click(cx.listener(|inbox, _, window, cx| inbox.dismiss_trash(window, cx))))
                    .child(focused_control("confirm-trash", "Move to Trash", &self.mail_control_focus[4])
                        .text_color(rgb(theme::palette().danger))
                        .on_click(cx.listener(|inbox, event: &ClickEvent, window, cx| {
                            if event.click_count() == 1 {
                                if inbox.batch_trash() {
                                    inbox.clear_batch_trash();
                                    inbox.act_checked(MailAction::Trash, cx);
                                    inbox.focus.focus(window);
                                    cx.notify();
                                    return;
                                }
                                inbox.act(MailAction::Trash, cx);
                                if inbox.confirm_trash.is_none() {
                                    inbox.focus.focus(window);
                                } else {
                                    inbox.dismiss_trash(window, cx);
                                }
                            }
                        }))))
            )
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if self.refresh_busy {
            return;
        }
        self.refresh_busy = true;
        let cursor = snapshot.mail_cursor.clone();
        let api = self.api.clone();
        let load = cx
            .background_executor()
            .spawn(async move { api.refresh(&cursor) });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |inbox, cx| {
                inbox.refresh_busy = false;
                match result {
                    Ok(snapshot) => inbox.apply_snapshot(snapshot, cx),
                    Err(_) => inbox.status = Some("Inbox refresh failed. Retrying…".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_sync(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if snapshot.syncing || self.sync_pending {
            return;
        }
        self.sync_pending = true;
        self.status = None;
        let csrf = snapshot.csrf.clone();
        let api = self.api.clone();
        let load = cx
            .background_executor()
            .spawn(async move { api.sync(&csrf) });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |inbox, cx| {
                inbox.sync_pending = false;
                inbox.status = Some(match result {
                    Ok(result) if result.errors.is_empty() => "Sync complete.".into(),
                    Ok(_) => "Some accounts could not sync. See Accounts.".into(),
                    Err(_) => "Sync could not finish. Try again.".into(),
                });
                inbox.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn submit_setup(&mut self, google: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snapshot), Some(form)) = (&self.snapshot, &self.setup) else {
            return;
        };
        if self.setup_pending || (google && !snapshot.google_configured) {
            return;
        }
        if !google && let Err(error) = imap_setup(&form.fields) {
            self.account_fields[form.last_field].focus(window);
            self.status = Some(error.into());
            cx.notify();
            return;
        }
        self.setup_pending = true;
        self.status = None;
        let fields = (!google).then(|| form.fields.clone());
        let api = self.api.clone();
        let csrf = snapshot.csrf.clone();
        let work = cx.background_executor().spawn(async move {
            match fields {
                Some(fields) => api.add_imap(&csrf, &imap_setup(&fields)?).map(|()| None),
                None => api.oauth_launch(&csrf).map(Some),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |inbox, window, cx| {
                inbox.setup_pending = false;
                inbox.status = Some(match result {
                    Ok(url) => {
                        if inbox.setup.take().is_some() {
                            inbox.focus.focus(window);
                        }
                        if let Some(url) = url {
                            cx.open_url(&url);
                            "Finish signing in to Google in your browser.".into()
                        } else {
                            inbox.refresh(cx);
                            "Account connected. Sync will start automatically.".into()
                        }
                    }
                    Err(_) => {
                        if !google
                            && inbox.account_buttons[2].is_focused(window)
                            && let Some(form) = &inbox.setup
                        {
                            inbox.account_fields[form.last_field].focus(window);
                        }
                        "Account connection could not be confirmed. Check the settings and try again.".into()
                    }
                });
                cx.notify();
            }).ok();
        }).detach();
        cx.notify();
    }

    fn account_field(&self, i: usize, label: &'static str, cx: &mut Context<Self>) -> Div {
        let form = self.setup.as_ref().unwrap();
        let value = if i == 1 {
            "•".repeat(form.fields[i].chars().count())
        } else {
            form.fields[i].clone()
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(theme::PREVIEW_SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::palette().muted))
                    .child(label),
            )
            .child(
                div()
                    .id(("account-field", i))
                    .h(px(theme::FIELD_HEIGHT))
                    .px_3()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .rounded(px(theme::CONTROL_RADIUS))
                    .bg(rgb(theme::palette().raised))
                    .border_1()
                    .border_color(rgb(theme::palette().control_border))
                    .cursor(CursorStyle::IBeam)
                    .track_focus(&self.account_fields[i])
                    .focus(theme::focus_ring)
                    .child(value)
                    .on_click(cx.listener(move |inbox, _, window, cx| {
                        if let Some(form) = &mut inbox.setup {
                            form.last_field = i;
                        }
                        inbox.account_fields[i].focus(window);
                        cx.notify();
                    })),
            )
    }

    fn account_form(&self, cx: &mut Context<Self>) -> Div {
        let google = self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.google_configured);
        let pending = self.setup_pending;
        let server_row =
            |inbox: &Self, server: usize, port: usize, label, cx: &mut Context<Self>| {
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(inbox.account_field(server, label, cx)),
                    )
                    .child(
                        div()
                            .w(px(theme::PORT_FIELD_WIDTH))
                            .flex_none()
                            .child(inbox.account_field(port, "Port", cx)),
                    )
            };
        div().flex_1().min_w_0().child(
            div()
                .id("account-setup")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .justify_center()
                .px_6()
                .py_8()
                .child(
                    div()
                        .w_full()
                        .max_w(px(theme::ACCOUNT_FORM_WIDTH))
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(theme::FORM_TITLE_SIZE))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Add account"),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme::LABEL_SIZE))
                                        .text_color(rgb(theme::palette().muted))
                                        .child(
                                            "Sign in with Google, or connect any IMAP mailbox \
                                             with an app password.",
                                        ),
                                ),
                        )
                        .child(
                            account_action(
                                "google-connect",
                                "Continue with Google",
                                &self.account_buttons[3],
                                ActionKind::Secondary,
                                google && !pending,
                            )
                            .w_full()
                            .justify_center()
                            .on_click(cx.listener(
                                |inbox, _, window, cx| inbox.submit_setup(true, window, cx),
                            )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .text_size(px(theme::PREVIEW_SIZE))
                                .text_color(rgb(theme::palette().muted))
                                .child(div().flex_1().h(px(1.)).bg(rgb(theme::palette().rule)))
                                .child("or connect with IMAP")
                                .child(div().flex_1().h(px(1.)).bg(rgb(theme::palette().rule))),
                        )
                        .child(self.account_field(0, "Email", cx))
                        .child(self.account_field(1, "App password", cx))
                        .child(self.account_field(2, "Username (optional)", cx))
                        .child(server_row(self, 3, 4, "IMAP server", cx))
                        .child(server_row(self, 5, 6, "SMTP server", cx))
                        .when_some(self.status.as_ref(), |form, status| {
                            form.child(
                                div()
                                    .text_size(px(theme::LABEL_SIZE))
                                    .text_color(rgb(theme::palette().muted))
                                    .child(status.clone()),
                            )
                        })
                        .child(
                            div()
                                .pt_2()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    account_action(
                                        "account-close",
                                        "Cancel",
                                        &self.account_buttons[4],
                                        ActionKind::Ghost,
                                        true,
                                    )
                                    .on_click(cx.listener(
                                        |inbox, _, window, cx| {
                                            inbox.setup = None;
                                            inbox.focus.focus(window);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    account_action(
                                        "imap-connect",
                                        if pending {
                                            "Connecting…"
                                        } else {
                                            "Connect IMAP"
                                        },
                                        &self.account_buttons[2],
                                        ActionKind::Primary,
                                        !pending,
                                    )
                                    .on_click(cx.listener(
                                        |inbox, _, window, cx| {
                                            inbox.submit_setup(false, window, cx)
                                        },
                                    )),
                                ),
                        ),
                ),
        )
    }

    fn attachment_list(&self, mail: &Summary, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_4()
            .border_t_1()
            .border_color(rgb(palette.rule))
            .child(
                div()
                    .text_size(px(theme::META_SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(palette.muted))
                    .child(format!(
                        "{} ATTACHMENT{}",
                        mail.attachments.len(),
                        if mail.attachments.len() == 1 { "" } else { "S" }
                    )),
            )
            .child(div().flex().flex_wrap().gap_2().children(
                mail.attachments.iter().enumerate().map(|(index, file)| {
                    let key = format!("{}:{}", mail.id, file.id);
                    let state = self.attachments.get(&key);
                    let name = if self.settings.privacy || file.filename.trim().is_empty() {
                        format!("Attachment {}", index + 1)
                    } else {
                        file.filename.clone()
                    };
                    let size = if file.size_is_estimate {
                        format!("About {}", theme::file_size(file.size))
                    } else {
                        theme::file_size(file.size)
                    };
                    let (detail, icon, label) = match state {
                        Some(AttachmentState::Saving) => ("Saving…".to_owned(), "sync", "Saving"),
                        Some(AttachmentState::Saved(_)) => {
                            ("Saved · Open".to_owned(), "forward", "Open file")
                        }
                        Some(AttachmentState::Failed) => (
                            "Download failed · Retry".to_owned(),
                            "download",
                            "Retry download",
                        ),
                        None => (size, "download", "Download"),
                    };
                    let id = mail.id.clone();
                    let file = file.clone();
                    div()
                        .id(("attachment", index))
                        .h(px(theme::FIELD_HEIGHT + 8.))
                        .pl_2()
                        .pr_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .border_1()
                        .border_color(rgb(palette.quiet_border))
                        .bg(rgb(palette.raised))
                        .cursor_pointer()
                        .hover(|chip| chip.bg(rgb(palette.control_hover)))
                        .tab_index(0)
                        .focus(theme::focus_ring)
                        .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
                        .child(
                            div()
                                .size(px(28.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(8.))
                                .bg(rgb(palette.soft))
                                .child(theme::icon("paperclip").text_color(rgb(palette.muted))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .max_w(px(theme::ATTACHMENT_NAME_WIDTH))
                                .child(
                                    div()
                                        .text_size(px(theme::LABEL_SIZE))
                                        .text_color(rgb(palette.ink))
                                        .text_ellipsis()
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme::META_SIZE))
                                        .font_family(theme::META_FONT)
                                        .text_color(rgb(palette.muted))
                                        .child(detail),
                                ),
                        )
                        .child(theme::icon(icon).text_color(rgb(palette.muted)))
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.save_attachment(id.clone(), file.clone(), cx)
                        }))
                }),
            ))
    }

    /// Asks where to save an attachment, then downloads it; a saved file opens.
    fn save_attachment(&mut self, id: String, file: Attachment, cx: &mut Context<Self>) {
        let key = format!("{id}:{}", file.id);
        match self.attachments.get(&key) {
            Some(AttachmentState::Saving) => return,
            Some(AttachmentState::Saved(path)) => return cx.open_with_system(path),
            _ => {}
        }
        let Some(csrf) = self.snapshot.as_ref().map(|state| state.csrf.clone()) else {
            return;
        };
        let filename = Path::new(&file.filename)
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty());
        // Privacy hides the name but keeps a common file type so the file opens with
        // its app; any other suffix could itself be private text.
        let name = match filename {
            Some(name) if !self.settings.privacy => name.to_owned(),
            _ => match filename
                .and_then(|name| Path::new(name).extension())
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase)
                .filter(|extension| PRIVATE_SAVE_TYPES.contains(&extension.as_str()))
            {
                Some(extension) => format!("attachment.{extension}"),
                None => "attachment".to_owned(),
            },
        };
        let prompt = cx.prompt_for_new_path(&download_dir(), Some(&name));
        let api = self.api.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let path = match prompt.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    eprintln!("ATTACHMENT_ERROR {error}");
                    this.update(cx, |inbox, cx| {
                        inbox.attachments.insert(key, AttachmentState::Failed);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let saving = key.clone();
            this.update(cx, |inbox, cx| {
                inbox.attachments.insert(saving, AttachmentState::Saving);
                cx.notify();
            })
            .ok();
            let target = path.clone();
            let saved = executor
                .spawn(async move {
                    let bytes = api.attachment(&csrf, &id, &file)?;
                    write_download(&target, &bytes)?;
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
                })
                .await;
            this.update(cx, |inbox, cx| {
                match &saved {
                    // The file now holds this attachment, so other chips no longer open it.
                    Ok(()) => inbox.attachments.retain(|_, state| {
                        !matches!(state, AttachmentState::Saved(saved) if saved == &path)
                    }),
                    Err(error) => eprintln!("ATTACHMENT_ERROR {error}"),
                }
                inbox.attachments.insert(
                    key,
                    match saved {
                        Ok(()) => AttachmentState::Saved(path),
                        Err(_) => AttachmentState::Failed,
                    },
                );
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        if !self.has_detail_pane() {
            self.reveal_mail_row(row, ScrollStrategy::Center);
        }
        if self.open != Some(row) {
            self.paper = false;
            self.attachments.clear();
        }
        self.selected = row;
        self.open = Some(row);
        self.confirm_trash = None;
        self.body = None;
        self.image_request.store(true, Ordering::Relaxed);
        self.image_request = Default::default();
        self.images.clear();
        self.body_error = None;
        self.body_request += 1;
        let request = self.body_request;
        let api = self.api.clone();
        let worker_id = id.clone();
        let privacy = self.settings.privacy;
        let images = self.settings.images();
        let load = cx
            .background_executor()
            .spawn(async move { api.body(&worker_id, &account, &version, privacy, images) });
        cx.spawn(async move |this, cx| {
            let body = load.await;
            this.update(cx, |inbox, cx| {
                if inbox.body_request != request || inbox.open != Some(row) {
                    return;
                }
                match body {
                    Ok(body) => {
                        if images {
                            inbox.load_images(id, body.image_sources(), request, cx);
                        }
                        inbox.body = Some(body);
                    }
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

    fn load_images(&self, id: String, sources: Vec<String>, request: u64, cx: &mut Context<Self>) {
        if sources.is_empty() {
            return;
        }
        let api = self.api.clone();
        let canceled = self.image_request.clone();
        let load = cx.background_executor().spawn(async move {
            let mut loaded = reader::ImageCache::new();
            let mut budget = 24 * 1024 * 1024;
            for source in sources {
                if canceled.load(Ordering::Relaxed) || budget == 0 {
                    break;
                }
                if let Ok((mime, bytes)) = api.image(&id, &source)
                    && let Some(image) = reader::decode_image(&mime, &bytes)
                    && let Some(size) = image.as_bytes(0).map(<[u8]>::len)
                    && size <= budget
                {
                    loaded.insert(source, image);
                    budget -= size;
                }
            }
            loaded
        });
        cx.spawn(async move |this, cx| {
            let loaded = load.await;
            this.update(cx, |inbox, cx| {
                if inbox.body_request == request && inbox.open.is_some() {
                    inbox.images = loaded;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn update_reader_settings(&mut self, toggle_privacy: bool, cx: &mut Context<Self>) {
        if toggle_privacy {
            self.settings.toggle_privacy();
            self.rebuild_list_rows();
            self.reveal_mail_row(self.open.unwrap_or(self.selected), ScrollStrategy::Center);
        } else if let Some(saved) = self.settings.toggle_images()
            && let Some(path) = &self.preference
        {
            let write = || {
                if let Some(directory) = path.parent() {
                    fs::create_dir_all(directory)?;
                }
                fs::write(path, if saved { "on" } else { "off" })
            };
            self.preference_error = write().is_err();
        }
        if let Some(row) = self.open {
            self.open_row(row, cx);
        } else {
            cx.notify();
        }
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        self.update_request = self.update_request.wrapping_add(1);
        let request = self.update_request;
        let channel = self.update_channel;
        self.update_status = UpdateStatus::Checking;
        cx.notify();
        let work = cx
            .background_executor()
            .spawn(async move { updates::check_updates(channel) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                if inbox.update_request != request {
                    return;
                }
                inbox.update_status = match result {
                    Ok(UpdateCheck::Current) => UpdateStatus::Current,
                    Ok(UpdateCheck::Available(update)) => UpdateStatus::Available(update),
                    Err(_) => UpdateStatus::Error,
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_update_channel(&mut self, cx: &mut Context<Self>) {
        let next = self.update_channel.toggled();
        self.update_channel = next;
        if let Some(path) = &self.preference {
            self.preference_error = updates::save_channel(path, next).is_err();
        }
        self.check_updates(cx);
    }

    /// Keeps keyboard selection in the visible range and opens or closes the reader.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_trash.is_some() || self.batch_trash() {
            match event.keystroke.key.as_str() {
                "escape" => self.dismiss_trash(window, cx),
                "tab" => {
                    let target = if self.mail_control_focus[5].is_focused(window) {
                        4
                    } else {
                        5
                    };
                    self.mail_control_focus[target].focus(window);
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if self.preview
            && event.keystroke.key == ","
            && modifiers.secondary()
            && !modifiers.alt
            && !modifiers.shift
        {
            self.toggle_settings(window, cx);
            cx.stop_propagation();
            return;
        }
        if !self.mail_page() && self.composer.is_none() && !self.commands.visible() {
            match event.keystroke.key.as_str() {
                "escape" if self.settings_page.is_some() => self.toggle_settings(window, cx),
                "escape" => self.close_work_page(window, cx),
                "[" if self.preview => self.toggle_sidebar(cx),
                "tab" if modifiers.shift => window.focus_prev(),
                "tab" => window.focus_next(),
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.preview {
            let handled = self.command_keys(event, window, cx);
            if handled || self.commands.visible() {
                return;
            }
        }
        if event.keystroke.key == "tab" {
            if let Some(form) = &mut self.setup
                && let Some(index) = self
                    .account_fields
                    .iter()
                    .position(|field| field.is_focused(window))
            {
                form.last_field = index;
            }
            if event.keystroke.modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.preview && self.setup.is_none() && self.search_keys(event, window, cx) {
            return;
        }
        if self.composer.is_some() {
            return self.compose_shortcut(event, window, cx);
        }
        if self.setup.is_some() {
            let key = &event.keystroke;
            if key.key == "escape" {
                self.setup = None;
                self.focus.focus(window);
            } else if !self.setup_pending
                && let Some(index) = self
                    .account_fields
                    .iter()
                    .position(|field| field.is_focused(window))
            {
                self.setup.as_mut().unwrap().last_field = index;
                if key.key == "enter" && !key.modifiers.modified() {
                    self.submit_setup(false, window, cx);
                    cx.stop_propagation();
                    return;
                }
                let form = self.setup.as_mut().unwrap();
                let value = &mut form.fields[index];
                if key.key == "backspace" {
                    value.pop();
                } else if key.modifiers.secondary() && key.key == "a" {
                    value.clear();
                } else {
                    let text = if key.modifiers.secondary() && key.key == "v" {
                        cx.read_from_clipboard().and_then(|item| item.text())
                    } else {
                        key.key_char.clone()
                    };
                    if let Some(text) = text {
                        value.extend(
                            text.chars()
                                .filter(|c| !c.is_control())
                                .take(1000usize.saturating_sub(value.chars().count())),
                        );
                    }
                }
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if event.keystroke.modifiers.modified() {
            return;
        }
        if event.keystroke.key == "p" {
            return self.update_reader_settings(true, cx);
        }
        if self.preview && event.keystroke.key == "[" {
            return self.toggle_sidebar(cx);
        }
        if self.open.is_some() && event.keystroke.key == "escape" {
            self.close_reader();
            self.reveal_mail_row(self.selected, ScrollStrategy::Center);
            self.focus.focus(window);
            cx.notify();
            return;
        }
        if !self.focus.is_focused(window) {
            if event.keystroke.key == "escape" {
                self.confirm_trash = None;
                self.focus.focus(window);
                cx.notify();
            }
            return;
        }
        if self.preview && event.keystroke.key == "c" {
            return self.show_composer(window, cx);
        }
        if self.preview
            && let [digit @ b'0'..=b'9'] = event.keystroke.key.as_bytes()
        {
            let filter = match usize::from(digit - b'0') {
                0 => None,
                n => match self.rail_accounts().get(n - 1) {
                    Some(account) => Some(account.id.clone()),
                    None => return,
                },
            };
            self.set_account_filter(filter, cx);
            return;
        }
        if self.rows.is_empty() {
            return;
        }
        let strategy = match event.keystroke.key.as_str() {
            "up" => {
                self.confirm_trash = None;
                self.selected = self.selected.saturating_sub(1);
                ScrollStrategy::Top
            }
            "down" => {
                self.confirm_trash = None;
                self.selected = (self.selected + 1).min(self.rows.len() - 1);
                ScrollStrategy::Bottom
            }
            "enter" | "o" => return self.open_row(self.selected, cx),
            "x" => return self.toggle_selected_checked(cx),
            "escape" => {
                if self.confirm_trash.take().is_none() {
                    self.close_reader();
                    self.reveal_mail_row(self.selected, ScrollStrategy::Center);
                }
                return cx.notify();
            }
            "e" => return self.act(MailAction::Archive, cx),
            "v" => return self.act(MailAction::Inbox, cx),
            "s" => {
                let Some(mail) = self.selected_mail() else {
                    return;
                };
                return self.act(
                    if mail.pinned {
                        MailAction::Unpin
                    } else {
                        MailAction::Pin
                    },
                    cx,
                );
            }
            "r" | "f" if self.open == Some(self.selected) => {
                return self.compose_from_reader(event.keystroke.key == "f", window, cx);
            }
            "b" => {
                return self.act(
                    if self.view == MailView::Snoozed {
                        MailAction::Unsnooze
                    } else {
                        MailAction::Snooze {
                            until: now_millis() + 3_600_000,
                        }
                    },
                    cx,
                );
            }
            _ => return,
        };
        self.reveal_mail_row(self.selected, strategy);
        cx.notify();
    }

    fn has_detail_pane(&self) -> bool {
        self.open.is_some() || self.setup.is_some()
    }

    fn working_width(&self, window: &Window) -> Pixels {
        let sidebar = if self.sidebar.open {
            theme::SIDEBAR_WIDTH
        } else {
            0.
        };
        window.viewport_size().width
            - px(sidebar + 2. * (theme::FRAME_GAP + theme::VIEWPORT_EDGE_INSET))
    }

    fn max_list_width(&self, window: &Window) -> Pixels {
        (self.working_width(window) - px(theme::READER_MIN + theme::SPLITTER_WIDTH))
            .max(px(theme::LIST_MIN))
    }

    fn split_list_width(&self, window: &Window) -> Pixels {
        self.list_width
            .unwrap_or_else(|| {
                (window.viewport_size().width * 0.31)
                    .clamp(px(theme::LIST_MIN), px(theme::LIST_MAX))
            })
            .min(self.max_list_width(window))
    }

    /// A sidebar group heading that folds its rows; the fold is saved with the layout.
    fn rail_section(
        &self,
        heading: Heading,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let folded = self.sidebar.folded(heading);
        keep_pointer_focus(div().id(label))
            .h(px(theme::NAV_HEADING_HEIGHT))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .rounded(px(theme::CONTROL_RADIUS))
            .text_size(px(theme::PREVIEW_SIZE))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme::palette().muted))
            .cursor_pointer()
            .hover(|row| row.text_color(rgb(theme::palette().ink)))
            .tab_index(0)
            .border_1()
            .focus(theme::focus_ring)
            .child(label)
            .child(
                theme::icon(if folded { "chevron-right" } else { "chevron" })
                    .size(px(12.))
                    .text_color(rgb(theme::palette().muted)),
            )
            .on_click(cx.listener(move |inbox, _, _, cx| inbox.toggle_fold(heading, cx)))
    }

    /// A mail view row; its count shows only when non-zero or while the view is open.
    fn mail_view_row(
        &self,
        view: MailView,
        icon: &'static str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let active = self.mail_page() && self.view == view;
        rail_control(view.label(), icon, view.label())
            .tab_index(0)
            .border_1()
            .focus(theme::focus_ring)
            .when(active, |row| {
                row.bg(rgba(theme::palette().nav_selected))
                    .text_color(rgb(theme::palette().ink))
            })
            .when(count > 0 || active && view.counted(), |row| {
                row.child(count_badge(count))
            })
            .on_click(cx.listener(move |inbox, event, window, cx| {
                inbox.activate_mail_view(view, event, window, cx);
            }))
    }

    fn settings_view(&self, section: Section, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let rail = div()
            .id("settings-rail")
            .w(px(theme::SETTINGS_RAIL_WIDTH))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .px_3()
            .py_4()
            .border_r_1()
            .border_color(rgb(palette.rule))
            .flex()
            .flex_col()
            .gap_4()
            .children(Group::ALL.into_iter().map(|group| {
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.muted))
                            .child(group.label()),
                    )
                    .children(group.sections().map(|item| {
                        keep_pointer_focus(rail_control(item.label(), item.icon(), item.label()))
                            .tab_index(0)
                            .border_1()
                            .focus(theme::focus_ring)
                            .when(item == section, |row| {
                                row.bg(rgba(palette.nav_selected))
                                    .text_color(rgb(palette.ink))
                            })
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                inbox.settings_page = Some(item);
                                cx.notify();
                            }))
                    }))
            }));
        let body = div()
            .id("settings-body")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px_8()
            .py_6()
            .child(
                div()
                    .max_w(px(theme::SETTINGS_MEASURE))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(theme::PREVIEW_SIZE))
                                    .text_color(rgb(palette.muted))
                                    .child(section.group().label()),
                            )
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(palette.ink))
                                    .child(section.label()),
                            )
                            .child(
                                div()
                                    .text_size(px(theme::LABEL_SIZE))
                                    .text_color(rgb(palette.muted))
                                    .child(section.description()),
                            ),
                    )
                    .child(self.settings_content(section, cx)),
            );
        div().size_full().flex().child(rail).child(body)
    }

    fn settings_content(&self, section: Section, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let accounts = self.rail_accounts();
        let note = |text: &'static str| {
            div()
                .text_size(px(theme::PREVIEW_SIZE))
                .text_color(rgb(palette.muted))
                .child(text)
        };
        let value = |text: String| {
            div()
                .flex_none()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(rgb(palette.muted))
                .child(text)
        };
        let rows: Vec<gpui::AnyElement> = match section {
            Section::Accounts => accounts
                .iter()
                .enumerate()
                .map(|(index, account)| {
                    setting_row(
                        self.account_label(index, account),
                        Some(
                            account
                                .error
                                .as_ref()
                                .map(|_| "Sync failed".to_owned())
                                .or_else(|| account.sync_status.clone())
                                .unwrap_or_else(|| "Connected".to_owned())
                                .into(),
                        ),
                        div()
                            .size(px(8.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(palette.category_ink[index % 6])),
                    )
                })
                .chain([setting_row(
                    "Add account",
                    Some("Connect Gmail, Outlook or any IMAP mailbox.".into()),
                    account_action(
                        "settings-add-account",
                        "Add account",
                        &self.rail_focus[3],
                        ActionKind::Secondary,
                        !self.setup_pending,
                    )
                    .on_click(
                        cx.listener(|inbox, _, window, cx| inbox.show_account_form(window, cx)),
                    ),
                )])
                .collect(),
            Section::Appearance => vec![
                setting_row(
                    "Theme",
                    Some("Lumen light or Lumen dark for this session.".into()),
                    div()
                        .flex()
                        .p(px(3.))
                        .gap_0p5()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .bg(rgb(palette.selected))
                        .child(segment("theme-light", "Light", !theme::is_dark()).on_click(
                            |_, _, cx| {
                                theme::set_dark(false);
                                cx.refresh_windows();
                            },
                        ))
                        .child(segment("theme-dark", "Dark", theme::is_dark()).on_click(
                            |_, _, cx| {
                                theme::set_dark(true);
                                cx.refresh_windows();
                            },
                        )),
                ),
                setting_row(
                    "Show sidebar",
                    Some("Press [ to show or hide it at any time.".into()),
                    switch("settings-sidebar", self.sidebar.open)
                        .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_sidebar(cx))),
                ),
            ],
            Section::Privacy => vec![
                setting_row(
                    "Hide personal information",
                    Some("Hides names, addresses and mail text until you turn it off.".into()),
                    switch("settings-privacy", self.settings.privacy).on_click(
                        cx.listener(|inbox, _, _, cx| inbox.update_reader_settings(true, cx)),
                    ),
                ),
                setting_row(
                    "Load remote images",
                    Some(
                        if self.settings.privacy {
                            "Shown only for this privacy session."
                        } else {
                            "Saved on this computer."
                        }
                        .into(),
                    ),
                    switch("settings-images", self.settings.images()).on_click(
                        cx.listener(|inbox, _, _, cx| inbox.update_reader_settings(false, cx)),
                    ),
                ),
            ],
            Section::Interaction => [
                ("Settings", SETTINGS_SHORTCUT),
                ("Show or hide the sidebar", "["),
                ("All accounts, or account 1 to 9", "0–9"),
                ("Move through mail", "↑ ↓"),
                ("Open mail", "Enter"),
                ("Archive", "E"),
                ("Move to Inbox", "V"),
                ("Reply or forward", "R  F"),
                ("Compose", "C"),
                ("Close", "Esc"),
            ]
            .into_iter()
            .map(|(label, key)| setting_row(label, None, shortcut_hint(key.into())))
            .collect(),
            Section::Reminders => {
                let now = now_millis();
                let reminders = self
                    .snapshot
                    .as_ref()
                    .map_or(&[][..], |snapshot| &snapshot.reply_reminders);
                let waiting = reminders
                    .iter()
                    .filter(|reminder| reminder.waiting())
                    .count();
                let due = reminders
                    .iter()
                    .filter(|reminder| reminder.due(now))
                    .count();
                vec![
                    setting_row(
                        "Waiting for a reply",
                        Some("Sent mail with a reminder and no answer yet.".into()),
                        value(waiting.to_string()),
                    ),
                    setting_row(
                        "Due now",
                        Some("Shown beside Waiting in the sidebar.".into()),
                        value(due.to_string()),
                    ),
                ]
            }
            Section::About => {
                let update_control = match &self.update_status {
                    UpdateStatus::Available(update) => {
                        let url = update.download_url.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                account_action(
                                    "settings-download-update",
                                    "Download",
                                    &self.update_focus[0],
                                    ActionKind::Primary,
                                    true,
                                )
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                            .child(
                                account_action(
                                    "settings-check-updates",
                                    "Check again",
                                    &self.update_focus[1],
                                    ActionKind::Secondary,
                                    true,
                                )
                                .on_click(cx.listener(|inbox, _, _, cx| inbox.check_updates(cx))),
                            )
                            .into_any_element()
                    }
                    _ => account_action(
                        "settings-check-updates",
                        "Check for updates",
                        &self.update_focus[1],
                        ActionKind::Secondary,
                        !self.update_status.is_checking(),
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| inbox.check_updates(cx)))
                    .into_any_element(),
                };
                vec![
                    setting_row(
                        "Version",
                        None,
                        value(format!("Emc² {}", updates::app_version())),
                    ),
                    setting_row(
                        "Updates",
                        Some(self.update_status.description(self.update_channel).into()),
                        update_control,
                    ),
                    setting_row(
                        "Receive nightly updates",
                        Some(
                            "Nightlies can be less reliable and use the same local data. Back up first. Switching back to stable does not downgrade the app."
                                .into(),
                        ),
                        switch(
                            "settings-nightly-channel",
                            self.update_channel.is_nightly(),
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_update_channel(cx))),
                    ),
                    setting_row(
                        "Storage",
                        Some("Mail, accounts and settings stay encrypted on this computer.".into()),
                        value(format!(
                            "{} account{}",
                            accounts.len(),
                            if accounts.len() == 1 { "" } else { "s" }
                        )),
                    ),
                ]
            }
            _ => vec![setting_row(
                "Saved by the mail service",
                Some(
                    "Your current choices still apply. Change them in the Electron build for now."
                        .into(),
                ),
                theme::icon(section.icon()),
            )],
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(settings_card(rows))
            .when(
                section == Section::Accounts && accounts.is_empty(),
                |content| content.child(note("No accounts yet.")),
            )
    }

    fn source_rail(&self, cx: &mut Context<Self>) -> Div {
        let ready = self.preview && self.snapshot.is_some();
        let running =
            self.sync_pending || self.snapshot.as_ref().is_some_and(|state| state.syncing);
        let accounts = self.rail_accounts();
        let inbox_count = self
            .snapshot
            .as_ref()
            .map(|snapshot| {
                let now = now_millis();
                snapshot
                    .messages
                    .iter()
                    .filter(|message| {
                        self.in_account_scope(message)
                            && MailView::INBOX
                                .iter()
                                .any(|view| view.includes(message, now))
                    })
                    .count()
            })
            .filter(|&count| count > 0);
        let draft_count = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.draft_count)
            .filter(|&count| count > 0);
        let now = now_millis();
        let count = |view: MailView| {
            self.snapshot.as_ref().map_or(0, |snapshot| {
                snapshot
                    .messages
                    .iter()
                    .filter(|mail| self.in_account_scope(mail) && view.includes(mail, now))
                    .count()
            })
        };
        let waiting_due = self.snapshot.as_ref().map_or(0, |snapshot| {
            snapshot
                .reply_reminders
                .iter()
                .filter(|reminder| reminder.due(now))
                .count()
        });
        // Settings and workspace pages replace the mail views, so none of them reads as current.
        let current = self.mail_page();
        let mut nav = div()
            .id("source-rail-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .pt_1()
            .pb_4();
        if ready {
            nav = nav.child(
                rail_row("compose", "add", "New message")
                    .tab_index(0)
                    .h(px(40.))
                    .rounded(px(theme::PRIMARY_RADIUS))
                    .bg(rgb(theme::palette().primary))
                    .text_color(rgb(theme::palette().primary_ink))
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(|button| button.bg(rgb(theme::palette().primary_hover)))
                    .border_1()
                    .focus(theme::focus_ring)
                    .on_click(cx.listener(|inbox, _, window, cx| inbox.show_composer(window, cx))),
            );
        }
        nav = nav.child(
            div()
                .mt_4()
                .child(self.rail_section(Heading::Workspace, "Workspace", cx))
                .when(!self.sidebar.folded(Heading::Workspace), |group| {
                    group.children(WorkPage::ALL.into_iter().map(|page| {
                        rail_control(page.icon(), page.icon(), page.label())
                            .when(self.work_page == Some(page), |row| {
                                row.bg(rgba(theme::palette().nav_selected))
                                    .text_color(rgb(theme::palette().ink))
                            })
                            .when(ready, |row| {
                                row.tab_index(0)
                                    .border_1()
                                    .focus(theme::focus_ring)
                                    .on_click(cx.listener(move |inbox, _, window, cx| {
                                        inbox.open_work_page(page, window, cx)
                                    }))
                            })
                            .when(!ready, |row| row.cursor_default())
                    }))
                }),
        );
        nav = nav.child(
            div()
                .mt_4()
                .child(self.rail_section(Heading::Mail, "Mail", cx))
                .when(!self.sidebar.folded(Heading::Mail), |mail| {
                    mail.when(ready, |mail| {
                        mail.child(self.mail_view_row(
                            MailView::Attention,
                            "star",
                            count(MailView::Attention),
                            cx,
                        ))
                    })
                    .child(
                        rail_control("inbox-view", "inbox", "Inbox")
                            .when_some(inbox_count, |row, count| row.child(count_badge(count)))
                            .when(current && self.view.inbox_tab().is_some(), |row| {
                                row.bg(rgba(theme::palette().nav_selected))
                                    .text_color(rgb(theme::palette().ink))
                            })
                            .when(self.preview, |row| {
                                row.tab_index(0)
                                    .border_1()
                                    .focus(theme::focus_ring)
                                    .on_click(cx.listener(|inbox, _, window, cx| {
                                        if inbox.view.inbox_tab().is_none() {
                                            inbox.switch_view(MailView::Primary, cx);
                                        } else if !inbox.mail_page() {
                                            inbox.settings_page = None;
                                            inbox.work_page = None;
                                            cx.notify();
                                        }
                                        if inbox.composer.is_none() && inbox.setup.is_none() {
                                            inbox.focus.focus(window);
                                        }
                                    }))
                            }),
                    )
                    .when(ready, |mail| {
                        let snoozed = count(MailView::Snoozed);
                        mail.child(
                            rail_control("drafts-outbox", "drafts", "Drafts")
                                .when(self.drafts_visible(), |row| {
                                    row.bg(rgba(theme::palette().nav_selected))
                                        .text_color(rgb(theme::palette().ink))
                                })
                                .when_some(draft_count, |row, count| row.child(count_badge(count)))
                                .tab_index(0)
                                .border_1()
                                .focus(theme::focus_ring)
                                .on_click(cx.listener(|inbox, _, window, cx| {
                                    inbox.show_drafts(window, cx)
                                })),
                        )
                        .when(
                            snoozed > 0 || current && self.view == MailView::Snoozed,
                            |mail| {
                                mail.child(self.mail_view_row(
                                    MailView::Snoozed,
                                    "snooze",
                                    snoozed,
                                    cx,
                                ))
                            },
                        )
                        .child(self.mail_view_row(
                            MailView::Handled,
                            "done",
                            count(MailView::Handled),
                            cx,
                        ))
                        .child(self.mail_view_row(MailView::Done, "archive", 0, cx))
                        .child(self.mail_view_row(MailView::Sent, "sent", 0, cx))
                        .child(self.mail_view_row(MailView::Waiting, "reply", waiting_due, cx))
                        .child(self.mail_view_row(
                            MailView::Cached,
                            "cached",
                            0,
                            cx,
                        ))
                    })
                }),
        );
        // Accounts has its own bounded scroller, so its heading and Add
        // account action cannot be stranded under the fixed footer.
        let account_group = div()
            .flex_none()
            .max_h(relative(0.30))
            .min_h_0()
            .flex()
            .flex_col()
            .px_3()
            .pt_2()
            .child(
                self.rail_section(Heading::Accounts, "Accounts", cx)
                    .flex_none(),
            )
            .when(!self.sidebar.folded(Heading::Accounts), |group| {
                group
                    .child(
                        div()
                            .id("accounts-scroll")
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(
                                rail_control("account-all", "accounts", "All accounts")
                                    .when(self.account_filter.is_none(), |row| {
                                        row.bg(rgba(theme::palette().nav_selected))
                                            .text_color(rgb(theme::palette().ink))
                                    })
                                    .when(self.preview, |row| {
                                        row.child(shortcut_hint("0".into()))
                                            .tab_index(0)
                                            .border_1()
                                            .focus(theme::focus_ring)
                                            .on_click(cx.listener(|inbox, event, window, cx| {
                                                inbox.activate_account_filter(
                                                    None, event, window, cx,
                                                );
                                            }))
                                    }),
                            )
                            .children(accounts.iter().enumerate().map(|(index, account)| {
                                let label = self.account_label(index, account);
                                let id = account.id.clone();
                                let active = self.account_filter.as_ref() == Some(&account.id);
                                div()
                                    .id(("account-filter", index))
                                    .min_h(px(theme::NAV_HEIGHT))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .rounded(px(theme::CONTROL_RADIUS))
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .text_size(px(theme::LABEL_SIZE))
                                    .text_color(rgb(theme::palette().nav_ink))
                                    .when(active, |row| {
                                        row.bg(rgba(theme::palette().nav_selected))
                                            .text_color(rgb(theme::palette().ink))
                                    })
                                    .when(self.preview, |row| {
                                        row.cursor_pointer()
                                            .hover(|row| row.bg(rgba(theme::palette().nav_selected)))
                                            .tab_index(0)
                                            .border_1()
                                            .focus(theme::focus_ring)
                                            .on_click(cx.listener(
                                                move |inbox, event, window, cx| {
                                                    inbox.activate_account_filter(
                                                        Some(id.clone()),
                                                        event,
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ))
                                    })
                                    .child(sender_visual::provider(account, self.settings.privacy))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .w_full()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .overflow_hidden()
                                                    .child(label),
                                            )
                                            .when_some(
                                                account.sync_status.as_deref().or(account
                                                    .error
                                                    .as_ref()
                                                    .map(|_| "Sync failed")),
                                                |row, status| {
                                                    row.child(
                                                        div()
                                                            .font_family(theme::META_FONT)
                                                            .text_size(px(theme::META_SIZE))
                                                            .text_color(rgb(theme::palette().muted))
                                                            .child(status.to_owned()),
                                                    )
                                                },
                                            ),
                                    )
                                    .when(self.preview && index < 9, |row| {
                                        row.child(shortcut_hint((index + 1).to_string().into()))
                                    })
                            })),
                    )
                    .when(ready, |group| {
                        group.child(
                            rail_control("account-add", "add", "Add account")
                                .flex_none()
                                .track_focus(&self.account_buttons[0])
                                .border_1()
                                .focus(theme::focus_ring)
                                .on_click(cx.listener(|inbox, _, window, cx| {
                                    inbox.show_account_form(window, cx)
                                })),
                        )
                    })
            });
        div()
            .w(px(theme::SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(theme::HEADER_HEIGHT))
                    .flex_none()
                    .pt(px(theme::HEADER_TOP_INSET))
                    .px_4()
                    .flex()
                    .items_center()
                    .when(cfg!(windows), |brand| {
                        brand
                            .occlude()
                            .window_control_area(gpui::WindowControlArea::Drag)
                    })
                    .child(theme::brand()),
            )
            .child(nav)
            .child(account_group)
            .when_some(self.status.as_ref(), |rail, status| {
                rail.child(
                    div()
                        .flex_none()
                        .px_4()
                        .pb_2()
                        .text_size(px(theme::PREVIEW_SIZE))
                        .text_color(rgb(theme::palette().muted))
                        .child(status.clone()),
                )
            })
            .when(ready, |rail| {
                let selected = self.account_filter.as_ref().and_then(|filter| {
                    accounts
                        .iter()
                        .position(|account| &account.id == filter)
                        .map(|index| (index, accounts[index]))
                });
                let card_label = selected.map_or_else(
                    || "Accounts".to_owned(),
                    |(index, account)| self.account_label(index, account),
                );
                let card_detail = match accounts.len() {
                    0 => "Connect an account".to_owned(),
                    1 => "1 connected account".to_owned(),
                    count => format!("{count} connected accounts"),
                };
                rail.child(
                    div()
                        .flex_none()
                        .px(px(theme::ROW_INSET - 4.))
                        .pb_1()
                        .child(
                            keep_pointer_focus(div().id("account-card"))
                                .track_focus(&self.rail_focus[2])
                                .w_full()
                                .p_1()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded(px(theme::CONTROL_RADIUS))
                                .cursor_pointer()
                                .hover(|card| card.bg(rgb(theme::palette().selected)))
                                .border_1()
                                .focus(theme::focus_ring)
                                .on_click(cx.listener(|inbox, _, window, cx| {
                                    inbox.settings_page = Some(Section::Accounts);
                                    inbox.work_page = None;
                                    inbox.confirm_trash = None;
                                    inbox.focus.focus(window);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .size(px(theme::ACCOUNT_CARD_AVATAR))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(theme::CONTROL_RADIUS))
                                        .border_1()
                                        .border_color(rgb(theme::palette().rule))
                                        .bg(rgb(theme::palette().raised))
                                        .child(match selected {
                                            Some((index, _)) => div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(rgb(theme::palette().category_ink[index % 6]))
                                                .into_any_element(),
                                            None => theme::icon("accounts").into_any_element(),
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_size(px(theme::PREVIEW_SIZE))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(theme::palette().ink))
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .child(card_label),
                                        )
                                        .child(
                                            div()
                                                .font_family(theme::META_FONT)
                                                .text_size(px(theme::META_SIZE))
                                                .text_color(rgb(theme::palette().muted))
                                                .child(card_detail),
                                        ),
                                ),
                        ),
                )
            })
            .when(ready, |rail| {
                let last_sync = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.last_sync);
                let synced = !running && last_sync.is_some();
                let sync_status = if running {
                    "Syncing…".into()
                } else if let Some(last_sync) = last_sync {
                    format!("Synced {}", theme::relative_date(last_sync, now_millis()))
                } else {
                    "Not synced".into()
                };
                rail.child(
                    div()
                        .min_h(px(theme::FOOTER_HEIGHT))
                        .py_2()
                        .flex_none()
                        .px(px(theme::ROW_INSET))
                        .border_t_1()
                        .border_color(rgb(theme::palette().rule))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(6.))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(if synced {
                                    theme::palette().success
                                } else {
                                    theme::palette().muted
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(theme::PREVIEW_SIZE))
                                .text_color(rgb(theme::palette().muted))
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(sync_status),
                        )
                        .child(
                            icon_control(
                                "settings",
                                "settings",
                                if self.settings_page.is_some() {
                                    "Close settings"
                                } else {
                                    "Settings"
                                },
                                &self.rail_focus[0],
                            )
                            .when(self.settings_page.is_some(), |button| {
                                button.bg(rgba(theme::palette().nav_selected))
                            })
                            .on_click(
                                cx.listener(|inbox, _, window, cx| {
                                    inbox.toggle_settings(window, cx)
                                }),
                            ),
                        )
                        .child(
                            icon_control(
                                "sync",
                                "sync",
                                if running { "Syncing…" } else { "Sync" },
                                &self.account_buttons[1],
                            )
                            .on_click(cx.listener(
                                |inbox, _, window, cx| {
                                    inbox.account_buttons[1].focus(window);
                                    inbox.start_sync(cx);
                                },
                            )),
                        ),
                )
            })
    }

    fn workspace_toolbar(&self, cx: &mut Context<Self>) -> Div {
        div()
            .h(px(theme::HEADER_HEIGHT))
            .flex_none()
            .pt(px(theme::HEADER_TOP_INSET))
            .pl_4()
            .when(!cfg!(windows) || self.preview, |bar| bar.pr_4())
            .when(cfg!(windows) && !self.preview, |bar| {
                bar.pr(px(theme::CAPTION_WIDTH * 3. + 8.))
            })
            .flex()
            .items_center()
            .gap_2()
            .when(self.preview, |bar| {
                bar.child(
                    icon_control(
                        "sidebar-toggle",
                        "sidebar",
                        if self.sidebar.open {
                            "Hide sidebar ([)"
                        } else {
                            "Show sidebar ([)"
                        },
                        &self.rail_focus[1],
                    )
                    .on_click(cx.listener(|inbox, _, _, cx| inbox.toggle_sidebar(cx))),
                )
            })
            .when(self.preview, |bar| {
                let (title, search, trailing) = self.header_controls(cx);
                bar.child(
                    header_side(theme::HEADER_TITLE_SIDE_WIDTH, 1.)
                        .min_w(px(theme::HEADER_TITLE_WIDTH))
                        .h_full()
                        .flex()
                        .items_center()
                        .when(cfg!(windows), |side| {
                            side.occlude()
                                .window_control_area(gpui::WindowControlArea::Drag)
                        })
                        .child(title),
                )
                .child(search)
                .child(
                    header_side(theme::HEADER_SIDE_WIDTH, 0.)
                        .gap_2()
                        .children(trailing)
                        .children(self.toolbar_settings(cx))
                        .when(cfg!(windows), |side| {
                            side.child(div().flex_none().w(px(theme::CAPTION_SPACER)))
                        }),
                )
            })
            .when(!self.preview, |bar| {
                bar.child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .when(cfg!(windows), |space| {
                            space
                                .occlude()
                                .window_control_area(gpui::WindowControlArea::Drag)
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.page_title()),
                )
            })
            .when(!self.preview, |bar| bar.children(self.toolbar_settings(cx)))
    }

    fn toolbar_settings(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut items = Vec::new();
        if self.preference_error {
            items.push(
                div()
                    .font_family(theme::META_FONT)
                    .text_size(px(theme::META_SIZE))
                    .text_color(rgb(theme::palette().muted))
                    .child("Image preference could not be saved.")
                    .into_any_element(),
            );
        }
        items.push(
            theme::toolbar_group()
                .child(
                    icon_control(
                        "appearance-toggle",
                        if theme::is_dark() { "sun" } else { "moon" },
                        if theme::is_dark() {
                            "Switch to Lumen light"
                        } else {
                            "Switch to Lumen dark"
                        },
                        &self.appearance_focus,
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        theme::set_dark(!theme::is_dark());
                        cx.refresh_windows();
                    })),
                )
                .children(
                    [
                        ("privacy-toggle", "eye", self.settings.privacy),
                        ("image-toggle", "image", self.settings.images()),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(index, (id, icon, enabled))| {
                        let label = match (index, enabled) {
                            (0, true) => "Privacy: on",
                            (0, false) => "Privacy: off",
                            (_, true) => "Images: on",
                            (_, false) => "Images: off",
                        };
                        toolbar_toggle(
                            id,
                            icon,
                            label,
                            &self.reader_toggles[index],
                            if index == 0 { enabled } else { !enabled },
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.update_reader_settings(index == 0, cx);
                        }))
                    }),
                )
                .into_any_element(),
        );
        items
    }

    #[cfg(windows)]
    fn window_caption(window: &Window) -> Div {
        div()
            .absolute()
            .top_0()
            .right_0()
            .h(px(theme::HEADER_HEIGHT + theme::HEADER_TOP_INSET))
            .flex()
            .child(caption_button(
                "caption-min",
                "caption-minimize",
                WindowControlArea::Min,
            ))
            .child(caption_button(
                "caption-max",
                if window.is_maximized() {
                    "caption-restore"
                } else {
                    "caption-maximize"
                },
                WindowControlArea::Max,
            ))
            .child(caption_button(
                "caption-close",
                "close",
                WindowControlArea::Close,
            ))
    }

    fn inbox_tabs(&self, cx: &mut Context<Self>) -> Div {
        let mut counts = [0usize; MailView::INBOX.len()];
        if let Some(snapshot) = &self.snapshot {
            let now = now_millis();
            for message in snapshot.messages.iter().filter(|mail| mail.unread) {
                if let Some(index) = MailView::INBOX
                    .iter()
                    .position(|tab| tab.includes(message, now))
                {
                    counts[index] += 1;
                }
            }
        }
        div()
            .px(px(theme::VIEWPORT_PADDING))
            .flex_none()
            .flex()
            .flex_wrap()
            .gap_1()
            .border_b_1()
            .border_color(rgb(theme::palette().rule))
            .children(
                MailView::INBOX
                    .into_iter()
                    .enumerate()
                    .filter(|(_, view)| self.preview || *view == MailView::Primary)
                    .map(|(index, view)| {
                        div()
                            .id(view.label())
                            .relative()
                            .h(px(theme::TAB_HEIGHT))
                            .my(px(theme::VIEWPORT_PADDING))
                            .px(px(10.))
                            .rounded(px(theme::VIEWPORT_TAB_RADIUS))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(theme::LABEL_SIZE))
                            .text_color(rgb(theme::palette().muted))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .when(self.view == view, |tab| {
                                tab.text_color(rgb(theme::palette().ink))
                                    .font_weight(FontWeight::MEDIUM)
                                    .bg(rgb(theme::palette().selected))
                            })
                            .child(
                                theme::icon(
                                    [
                                        "inbox",
                                        "social",
                                        "promotions",
                                        "newsletters",
                                        "transactions",
                                        "updates",
                                    ][index],
                                )
                                .size(px(14.))
                                .text_color(rgb(
                                    if self.view == view {
                                        theme::palette().accent
                                    } else {
                                        theme::palette().muted
                                    },
                                )),
                            )
                            .child(view.label())
                            .when(counts[index] > 0, |tab| {
                                tab.child(
                                    div()
                                        .px(px(5.))
                                        .rounded_full()
                                        .bg(rgb(theme::palette().raised))
                                        .font_family(theme::META_FONT)
                                        .text_size(px(theme::META_SIZE))
                                        .text_color(rgb(theme::palette().muted))
                                        .child(counts[index].to_string()),
                                )
                            })
                            .when(self.preview, |tab| {
                                tab.tab_index(0)
                                    .cursor_pointer()
                                    .hover(|tab| tab.bg(theme::hover()))
                                    .border_1()
                                    .focus(theme::focus_ring)
                                    .on_click(cx.listener(move |inbox, event, window, cx| {
                                        inbox.activate_mail_view(view, event, window, cx);
                                    }))
                            })
                    }),
            )
    }

    /// Fetch at most four visible-domain logos at once. Failed lookups are
    /// remembered for this window; scrolling cannot repeatedly hit a sender.
    fn request_logo(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.settings.privacy
            || !self.settings.images()
            || self.logo_requested.len() >= 128
            || self.logo_inflight >= 4
        {
            return;
        }
        let Some(domain) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.messages.get(*self.rows.get(row)?))
            .and_then(|mail| mail.address.as_deref())
            .and_then(emc2_gpui_prototype::sender::logo_domain)
        else {
            return;
        };
        if self.logo_requested.contains(&domain) {
            return;
        }
        // Remember misses too; four in-flight requests and 128 domains bound
        // both work and the cache independently of mailbox size.
        self.logo_requested.insert(domain.clone());
        self.logo_inflight += 1;
        let api = self.api.clone();
        let load = cx.background_executor().spawn(async move {
            api.logo(&domain)
                .ok()
                .and_then(|(mime, bytes)| sender_visual::decode(&mime, &bytes))
                .map(|image| (domain, image))
        });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |inbox, cx| {
                inbox.logo_inflight -= 1;
                if let Some((domain, image)) = result {
                    inbox.logos.insert(domain, image);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn row_actions(&self, row: usize, mail: &Summary, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let enabled = !self.action_pending
            && !self.sync_pending
            && !self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.syncing);
        let actions = [
            ("archive", "Archive", MailAction::Archive),
            (
                "snooze",
                "Snooze for one hour",
                MailAction::Snooze {
                    until: now_millis() + 3_600_000,
                },
            ),
            (
                "read",
                if mail.unread {
                    "Mark as read"
                } else {
                    "Mark as unread"
                },
                if mail.unread {
                    MailAction::Read
                } else {
                    MailAction::Unread
                },
            ),
            (
                "star",
                if mail.pinned {
                    "Unpin email"
                } else {
                    "Pin email"
                },
                if mail.pinned {
                    MailAction::Unpin
                } else {
                    MailAction::Pin
                },
            ),
            ("trash", "Move to Trash", MailAction::Trash),
        ];
        div()
            .id(("row-actions", row))
            .absolute()
            .right(px(6.))
            .top(px(3.))
            .h(px(32.))
            .flex()
            .items_center()
            .gap_0p5()
            .px_1()
            .rounded(px(6.))
            .bg(rgb(theme::palette().control_hover))
            .children(
                actions
                    .into_iter()
                    .filter(|(_, _, action)| self.view.allows(mail, *action, now_millis()))
                    .map(|(icon, label, action)| {
                        let identity = (mail.id.clone(), mail.account_id.clone());
                        div()
                            .id((icon, row))
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|button| button.bg(rgb(theme::palette().raised)))
                            .tooltip(move |_, cx| cx.new(|_| ControlTooltip(label)).into())
                            .child(theme::icon(icon).size(px(14.)))
                            .on_click(cx.listener(move |inbox, _, window, cx| {
                                cx.stop_propagation();
                                if !enabled {
                                    return;
                                }
                                let Some(mail) = inbox.snapshot.as_ref().and_then(|snapshot| {
                                    emc2_gpui_prototype::mail::row_target(
                                        &snapshot.messages,
                                        &inbox.rows,
                                        row,
                                        (&identity.0, &identity.1),
                                    )
                                }) else {
                                    return;
                                };
                                inbox.focus.focus(window);
                                if matches!(action, MailAction::Trash) {
                                    inbox.selected = row;
                                    inbox.confirm_trash =
                                        Some((mail.id.clone(), mail.account_id.clone()));
                                    inbox.mail_control_focus[5].focus(window);
                                    cx.notify();
                                } else {
                                    let action = if matches!(action, MailAction::Snooze { .. }) {
                                        MailAction::Snooze {
                                            until: now_millis() + 3_600_000,
                                        }
                                    } else {
                                        action
                                    };
                                    inbox.act_on(row, action, cx);
                                }
                            }))
                    }),
            )
    }

    /// Renders the visible rows for GPUI's virtual scrolling list.
    fn row(
        &mut self,
        row: usize,
        split: bool,
        list_focused: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.request_logo(row, cx);
        let message = &self
            .snapshot
            .as_ref()
            .expect("rows require a snapshot")
            .messages[self.rows[row]];
        let hidden = self.settings.privacy;
        let sender = if hidden {
            "••••••••".into()
        } else {
            message.sender.clone()
        };
        let date = (!hidden).then(|| theme::relative_date(message.date, now_millis()));
        let subject = if hidden {
            "••••••••".into()
        } else {
            message.subject.clone()
        };
        let preview = if hidden {
            String::new()
        } else {
            preview_text(&message.preview)
        };
        let selected = self.selected == row;
        let open = self.open == Some(row);
        let weight = if message.unread {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        };
        let ink = rgb(if message.unread {
            theme::palette().ink
        } else {
            theme::palette().read_ink
        });
        let row_element = div()
            .id(("message", row))
            .relative()
            .rounded(px(theme::CONTROL_RADIUS))
            .w_full()
            .h(px(if split {
                theme::ROW_HEIGHT
            } else {
                theme::COMPACT_ROW_HEIGHT
            }))
            .px(px(theme::ROW_INSET))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .when(!selected && !open, |this| {
                this.hover(|this| this.bg(theme::hover()))
            })
            .when(selected, |this| this.bg(rgb(theme::palette().selected)))
            .when(open, |this| this.bg(rgb(theme::palette().selected)))
            .when(open || (selected && list_focused), |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px(4.))
                        .top(px(10.))
                        .bottom(px(10.))
                        .rounded_full()
                        .w(px(theme::ROW_MARK_WIDTH))
                        .bg(rgb(theme::palette().accent)),
                )
            })
            // Build controls only for the hovered row, not hidden toolbars
            // for every message in the viewport.
            .on_hover(cx.listener(move |inbox, hovered, _, cx| {
                let next = if *hovered {
                    Some(row)
                } else if inbox.hovered_row == Some(row) {
                    None
                } else {
                    inbox.hovered_row
                };
                if inbox.hovered_row != next {
                    inbox.hovered_row = next;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |inbox, event: &ClickEvent, window, cx| {
                inbox.focus.focus(window);
                inbox.confirm_trash = None;
                inbox.selected = row;
                if event.click_count() == 2 {
                    inbox.open_row(row, cx);
                } else {
                    cx.notify();
                }
            }))
            .child(
                if controls::show_row_checkbox(
                    self.preview,
                    self.hovered_row == Some(row),
                    self.controls.is_checked(message),
                ) {
                    self.checkbox(row, message, cx).into_any_element()
                } else {
                    sender_visual::avatar(
                        &sender,
                        message.address.as_deref().unwrap_or(&sender),
                        hidden,
                        message.unread,
                        if hidden || !self.settings.images() {
                            None
                        } else {
                            message
                                .address
                                .as_deref()
                                .and_then(emc2_gpui_prototype::sender::logo_domain)
                                .and_then(|domain| self.logos.get(&domain).cloned())
                        },
                    )
                    .into_any_element()
                },
            );
        if split {
            row_element.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(1)
                                    .text_ellipsis()
                                    .text_size(px(theme::LABEL_SIZE))
                                    .font_weight(weight)
                                    .text_color(ink)
                                    .child(sender),
                            )
                            .when_some(date, |line, date| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .font_family(theme::META_FONT)
                                        .text_size(px(theme::META_SIZE))
                                        .text_color(rgb(theme::palette().muted))
                                        .child(date),
                                )
                            }),
                    )
                    .child(subject_line(
                        &subject,
                        &preview,
                        ink,
                        message.unread,
                        Some(
                            (self.split_list_width(window)
                                - px(16. + 2. * theme::ROW_INSET + 24. + 8.))
                            .max(px(1.)),
                        ),
                    )),
            )
        } else {
            row_element
                .text_size(px(theme::LABEL_SIZE))
                .child(
                    div()
                        .w(px(theme::COMPACT_SENDER_WIDTH))
                        .flex_none()
                        .text_ellipsis()
                        .font_weight(weight)
                        .text_color(ink)
                        .child(sender),
                )
                .child(div().flex_1().min_w_0().child(subject_line(
                    &subject,
                    &preview,
                    ink,
                    message.unread,
                    None,
                )))
                .when_some(date, |row, date| {
                    row.child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme::palette().muted))
                            .font_family(theme::META_FONT)
                            .text_size(px(theme::META_SIZE))
                            .child(date),
                    )
                })
                .when(self.preview && self.hovered_row == Some(row), |element| {
                    element.child(self.row_actions(row, message, cx))
                })
        }
    }

    /// Shows the current body or a loading or empty state.
    fn reader(&mut self, list_width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let reader_width = self.working_width(window) - list_width - px(theme::SPLITTER_WIDTH);
        let text_indent = if reader_width >= px(600.) {
            theme::READER_TEXT_INDENT
        } else {
            0.
        };
        let content = match (self.open, &self.snapshot) {
            (Some(row), Some(snapshot)) => {
                let message = &snapshot.messages[self.rows[row]];
                let body = self.body.as_ref();
                let paper = self.paper && theme::is_dark();
                let content = body.map(|body| {
                    reader::content(
                        body,
                        &self.images,
                        if paper {
                            &theme::LIGHT
                        } else {
                            theme::palette()
                        },
                    )
                });
                div()
                    .w_full()
                    .max_w(px(theme::READER_MEASURE))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div().flex().items_start().gap_2().child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(theme::SUBJECT_SIZE))
                                .line_height(relative(1.25))
                                .font_weight(FontWeight::MEDIUM)
                                .child(body.map(|body| body.subject.clone()).unwrap_or_default()),
                        ),
                    )
                    .child(div().flex().flex_wrap().items_start().gap_3().when_some(
                        body,
                        |line, body| {
                            let index = snapshot
                                .accounts
                                .iter()
                                .position(|account| account.id == message.account_id)
                                .unwrap_or(0);
                            line.child(theme::avatar(
                                body.sender.chars().next().unwrap_or(' ').to_string(),
                                index,
                                theme::READER_AVATAR_SIZE,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .text_size(px(theme::LABEL_SIZE))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(body.sender.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_color(rgb(theme::palette().muted))
                                                    .text_size(px(theme::PREVIEW_SIZE))
                                                    .child(body.address.clone()),
                                            ),
                                    )
                                    .when_some(
                                        message.to.as_deref().filter(|to| !to.trim().is_empty()),
                                        |column, to| {
                                            column.child(
                                                div()
                                                    .text_color(rgb(theme::palette().muted))
                                                    .font_family(theme::META_FONT)
                                                    .text_size(px(theme::META_SIZE))
                                                    .child(if self.settings.privacy {
                                                        "To ••••••••".to_owned()
                                                    } else {
                                                        format!("To {to}")
                                                    }),
                                            )
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .when(reader_width < px(600.), |actions| {
                                        actions.w_full().justify_end()
                                    })
                                    .when(!self.settings.privacy, |actions| {
                                        actions.child(
                                            div()
                                                .flex_none()
                                                .mr_2()
                                                .text_size(px(theme::PREVIEW_SIZE))
                                                .text_color(rgb(theme::palette().muted))
                                                .child(mail_date::full_date(message.date)),
                                        )
                                    })
                                    .when(self.preview, |actions| {
                                        actions.children(self.reader_heading(row, message, cx))
                                    })
                                    .when(theme::is_dark() && !body.nodes.is_empty(), |actions| {
                                        actions.child(
                                            toolbar_toggle(
                                                "reader-paper",
                                                "paper",
                                                if paper {
                                                    "Use dark background"
                                                } else {
                                                    "Use light background"
                                                },
                                                &self.paper_focus,
                                                paper,
                                            )
                                            .on_click(
                                                cx.listener(|inbox, _, _, cx| {
                                                    inbox.paper = !inbox.paper;
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    }),
                            )
                        },
                    ))
                    .when_some(content, |this, (element, _)| {
                        this.child(div().min_w_0().pl(px(text_indent)).child(if paper {
                            div()
                                .p(px(theme::PAPER_INSET))
                                .rounded(px(theme::PRIMARY_RADIUS))
                                .bg(rgb(theme::LIGHT.raised))
                                .border_1()
                                .border_color(rgb(theme::DARK.quiet_border))
                                .child(element)
                        } else {
                            div().child(element)
                        }))
                    })
                    .when(body.is_some() && !message.attachments.is_empty(), |this| {
                        this.child(
                            div()
                                .pl(px(text_indent))
                                .child(self.attachment_list(message, cx)),
                        )
                    })
                    .when(body.is_some() && self.preview, |this| {
                        this.child(
                            div()
                                .pl(px(text_indent))
                                .child(self.reader_reply_actions(cx)),
                        )
                    })
                    .when(self.body.is_none(), |this| {
                        this.child(
                            self.body_error
                                .clone()
                                .unwrap_or_else(|| "Loading message…".into()),
                        )
                    })
            }
            _ => div()
                .text_color(rgb(theme::palette().muted))
                .child("Open a message to read it here."),
        };
        div().flex_1().min_w_0().min_h_0().child(
            div()
                .id("reader")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.reader_scroll)
                .flex()
                .flex_col()
                .items_center()
                .gap_4()
                .p(px(theme::READER_INSET))
                .child(content.flex_none()),
        )
    }
}

impl Render for Inbox {
    /// Lays out the source rail, virtual inbox, and resizable reading pane.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let split = self.has_detail_pane();
        let list_focused = self.focus.is_focused(window);
        let list_width = self.split_list_width(window);
        let list = div()
            .when(split, |list| list.w(list_width).flex_none())
            .when(!split, |list| list.flex_1())
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .when(self.view.inbox_tab().is_none(), |list| {
                list.child(
                    div()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(theme::palette().rule))
                        .child(self.view.label()),
                )
            })
            .when(self.preview && self.setup.is_none(), |list| {
                list.child(self.batch_bar(!split, cx))
            })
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
                if self.rows.is_empty() {
                    return this.child(
                        div()
                            .p_4()
                            .text_color(rgb(theme::palette().muted))
                            .child("No messages in this view."),
                    );
                }
                this.child(
                    uniform_list(
                        "messages",
                        self.list_rows.len(),
                        cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                            let today = mail_date::day(now_millis());
                            range
                                .map(|index| match this.list_rows[index] {
                                    ListRow::Mail(row) => this
                                        .row(row, split, list_focused, window, cx)
                                        .into_any_element(),
                                    ListRow::Date(day) => div()
                                        .w_full()
                                        .h(px(if split {
                                            theme::ROW_HEIGHT
                                        } else {
                                            theme::COMPACT_ROW_HEIGHT
                                        }))
                                        .flex()
                                        .items_end()
                                        .pb(px(8.))
                                        .px(px(theme::ROW_INSET))
                                        .font_family(theme::META_FONT)
                                        .text_size(px(theme::META_SIZE))
                                        .text_color(rgb(theme::palette().muted))
                                        .child(mail_date::group_label(day, today).to_uppercase())
                                        .into_any_element(),
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(self.scroll.clone())
                    .px(px(8.))
                    .flex_1()
                    .min_h_0(),
                )
            });
        let splitter = div()
            .id("splitter")
            .w(px(theme::SPLITTER_WIDTH))
            .h_full()
            .flex_none()
            .border_l_1()
            .border_color(rgb(theme::palette().rule))
            .hover(|this| this.bg(theme::hover()))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|inbox, event: &gpui::MouseDownEvent, window, _| {
                    inbox.drag_start = Some((event.position.x, inbox.split_list_width(window)));
                }),
            );
        let detail = if self.setup.is_some() {
            self.account_form(cx)
        } else if split {
            let mut reader = div().flex_1().min_w_0().flex().flex_col();
            if self.preview {
                if self.open != Some(self.selected) {
                    reader = reader.child(
                        div()
                            .px_4()
                            .pt_1()
                            .font_family(theme::META_FONT)
                            .text_size(px(theme::META_SIZE))
                            .text_color(rgb(theme::palette().muted))
                            .child("Actions apply to the highlighted message"),
                    );
                }
                reader = reader.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_none()
                        .min_h(px(theme::LIST_TOOLBAR_HEIGHT))
                        .px(px(theme::ROW_INSET))
                        .border_b_1()
                        .border_color(rgb(theme::palette().rule))
                        .child(self.mail_controls(true, cx).flex_none())
                        .child(self.reader_navigation(cx)),
                );
            }
            reader.child(self.reader(list_width, window, cx))
        } else {
            div()
        };

        let root = div()
            .id("inbox")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .bg(theme::frame_fill())
            .text_color(rgb(theme::palette().ink))
            .text_size(px(theme::BODY_SIZE))
            .font_family(theme::UI_FONT)
            .line_height(relative(19. / theme::BODY_SIZE))
            .capture_key_down(cx.listener(|_, _, _, cx| {
                if theme::set_keyboard_focus(true) {
                    cx.refresh_windows();
                }
            }))
            .on_key_down(cx.listener(Self::on_key))
            .child(theme::pointer_modality())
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
                        inbox.list_width = Some(
                            (width + event.position.x - from)
                                .clamp(px(theme::LIST_MIN), inbox.max_list_width(window)),
                        );
                        cx.notify();
                    }
                }),
            )
            .when(self.sidebar.open, |root| root.child(self.source_rail(cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.workspace_toolbar(cx))
                    .when_some(self.startup_warning, |workspace, warning| {
                        workspace.child(
                            div()
                                .mx_4()
                                .py_1()
                                .text_size(px(theme::LABEL_SIZE))
                                .text_color(rgb(theme::palette().muted))
                                .child(warning),
                        )
                    })
                    .child(
                        div()
                            .id("working-viewport")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .m(px(theme::FRAME_GAP))
                            .p(px(theme::VIEWPORT_EDGE_INSET))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(theme::viewport_surface())
                            .when_some(self.settings_page, |viewport, section| {
                                viewport.child(self.settings_view(section, cx))
                            })
                            .when_some(self.work_page, |viewport, page| {
                                viewport.child(self.work_view(page, cx))
                            })
                            .when(self.mail_page(), |viewport| {
                                viewport
                                    .when(self.preview, |viewport| {
                                        viewport.children(self.search_feedback(cx))
                                    })
                                    .when(self.view.inbox_tab().is_some(), |viewport| {
                                        viewport.child(self.inbox_tabs(cx))
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .flex()
                                            .child(list)
                                            .when(split, |panes| {
                                                panes.child(splitter).child(detail)
                                            }),
                                    )
                            }),
                    )
                    .when(self.composer.is_some(), |workspace| {
                        workspace.child(
                            div()
                                .id("floating-composer")
                                .occlude()
                                .absolute()
                                .right(px(theme::COMPOSE_MARGIN))
                                .bottom(px(theme::COMPOSE_MARGIN))
                                .w(relative(theme::COMPOSE_WIDTH_FRACTION))
                                .h(relative(theme::COMPOSE_HEIGHT_FRACTION))
                                .when(self.compose_expanded(), |card| {
                                    card.w(relative(0.9)).h(relative(0.9))
                                })
                                .when(self.compose_minimized(), |card| card.h(px(65.)))
                                .when(!self.compose_expanded(), |card| {
                                    card.max_w(px(theme::COMPOSE_WIDTH))
                                        .max_h(px(theme::COMPOSE_HEIGHT))
                                })
                                .child(self.compose_pane(window, cx)),
                        )
                    }),
            )
            .when(self.confirm_trash.is_some() || self.batch_trash(), |root| {
                root.child(self.trash_modal(cx))
            })
            .when(self.commands.visible(), |root| {
                root.child(self.command_palette(cx))
            });
        #[cfg(windows)]
        let root = root
            .child(Self::window_caption(window))
            .when(!window.is_maximized(), |root| {
                root.child(
                    div()
                        .id("window-top-resize")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(theme::CAPTION_RESIZE_INSET))
                        .occlude(),
                )
            });
        root
    }
}

fn main() {
    #[cfg(windows)]
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--profile-service")) {
        std::process::exit(profile_service());
    }
    #[cfg(windows)]
    if env::var("EMC2_PROTOTYPE_TITLE").as_deref() == Ok("Emc²") {
        let _ = emc2_gpui_prototype::windows_app_id::set_process();
    }
    #[cfg(target_os = "linux")]
    if env::var_os("EMC2_PROTOTYPE_PORT").is_none() {
        match desktop_linux::Desktop::start() {
            Ok(desktop) => {
                if desktop.check {
                    match desktop.api.snapshot() {
                        Ok(_) => {
                            println!("startup: passed (Linux GPUI and bundled Rust mail service)")
                        }
                        Err(error) => {
                            eprintln!("Could not load the startup mailbox: {error}");
                            drop(desktop);
                            std::process::exit(1);
                        }
                    }
                } else {
                    run_window(
                        desktop.api.clone(),
                        Some(desktop.preference.clone()),
                        desktop.warning,
                    );
                    if let Err(error) = desktop.api.drain() {
                        eprintln!("Could not finish pending mail work before closing: {error}");
                    }
                }
                return;
            }
            Err(error) => {
                eprintln!("Could not start Emc²: {error}");
                std::process::exit(1);
            }
        }
    }
    #[cfg(target_os = "macos")]
    let (sidecar, api, preference) = match macos_service::launch() {
        Ok(Some((sidecar, api, preference))) => (sidecar, api, Some(preference)),
        Ok(None) => return,
        Err(error) => {
            eprintln!("Could not start Emc²: {error}");
            std::process::exit(1);
        }
    };
    #[cfg(not(target_os = "macos"))]
    let api = match MailApi::from_launcher() {
        Ok(api) => api,
        Err(error) => {
            eprintln!("Start the GPUI window with its launcher. {error}");
            std::process::exit(1);
        }
    };
    #[cfg(not(target_os = "macos"))]
    let preference = env::var_os("EMC2_PREVIEW_IMAGE_PREF").map(PathBuf::from);
    #[cfg(not(target_os = "macos"))]
    run_window(api, preference, None);
    #[cfg(target_os = "macos")]
    run_window(api, preference, None, sidecar);
}

fn run_window(
    api: MailApi,
    preference: Option<PathBuf>,
    warning: Option<&'static str>,
    #[cfg(target_os = "macos")] sidecar: macos_service::Sidecar,
) {
    let title = env::var("EMC2_PROTOTYPE_TITLE").unwrap_or_else(|_| "Emc²".into());
    #[cfg(target_os = "macos")]
    window_close::install_native_quit_guard();
    Application::new()
        .with_assets(theme::Assets)
        .run(move |cx: &mut App| {
            #[cfg(target_os = "macos")]
            {
                let mut sidecar = Some(sidecar);
                cx.on_app_quit(move |_| {
                    drop(sidecar.take());
                    std::future::ready(())
                })
                .detach();
            }
            theme::load_fonts(cx).expect("load bundled Lumen typefaces");
            compose_input::bind_keys(cx);
            #[cfg(not(target_os = "linux"))]
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    #[cfg(target_os = "macos")]
                    window_close::allow_native_quit();
                    cx.quit();
                }
            })
            .detach();
            let dimensions = if cfg!(target_os = "macos") {
                size(px(1280.), px(800.))
            } else {
                size(px(1440.), px(900.))
            };
            let bounds = Bounds::centered(None, dimensions, cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(900.), px(560.))),
                    window_background: if theme::translucent() {
                        gpui::WindowBackgroundAppearance::Blurred
                    } else {
                        gpui::WindowBackgroundAppearance::Opaque
                    },
                    titlebar: Some(TitlebarOptions {
                        title: Some(title.into()),
                        appears_transparent: cfg!(windows),
                        ..Default::default()
                    }),
                    #[cfg(target_os = "linux")]
                    app_id: Some("emc2".into()),
                    ..Default::default()
                },
                move |window, cx| {
                    #[cfg(target_os = "linux")]
                    linux_icon::set();
                    let inbox = cx.new(|cx| Inbox::new(api, preference, warning, window, cx));
                    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
                    window_close::guard(window, cx, inbox.downgrade());
                    inbox
                },
            )
            .expect("open the GPUI window");
            #[cfg(target_os = "macos")]
            cx.activate(true);
        });
}

#[cfg(windows)]
fn profile_service() -> i32 {
    use emc2_gpui_prototype::profile_access::{ProfileError, ProfileLock};
    use std::{
        io::{self, Write},
        path::Path,
        process::{Command, Stdio},
    };

    fn run() -> Result<(), Box<dyn std::error::Error>> {
        let args: Vec<_> = env::args_os().skip(2).collect();
        let [profile, node, script] = args.as_slice() else {
            return Err("Invalid preview service launch.".into());
        };
        let path = Path::new(profile).canonicalize()?;
        let lock = ProfileLock::acquire(&path)?;
        if !path.join("mail/mail.sqlite").is_file() {
            return Err("No existing mail database.".into());
        }
        let key = lock.resolve_install_key()?;
        let mut service = Command::new(node)
            .args(["--import", "tsx"])
            .arg(script)
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()?;
        let mut input = service.stdin.take().unwrap();
        if let Err(error) = lock
            .keep_locked_in(&service)
            .and_then(|()| writeln!(input, "{}", key.as_str()))
        {
            drop(input);
            let _ = service.wait();
            return Err(error.into());
        }
        drop(key);
        std::thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            drop(input);
        });
        if !service.wait()?.success() {
            return Err("The profile mail service exited unsuccessfully.".into());
        }
        Ok(())
    }

    match run() {
        Ok(()) => 0,
        Err(error)
            if matches!(
                error.downcast_ref::<ProfileError>(),
                Some(ProfileError::InUse)
            ) =>
        {
            2
        }
        Err(_) => 1,
    }
}
