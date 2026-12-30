//! Native inbox window.
mod commands;
mod compose_input;
mod composer;
mod controls;
mod drafts_page;
mod icons;
#[cfg(target_os = "linux")]
mod desktop_linux;
#[cfg(target_os = "linux")]
mod linux_icon;
#[cfg(target_os = "macos")]
mod macos_service;
mod reader;
mod sender_visual;
mod settings;
mod theme;
mod ui;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod window_close;
mod form_input;
mod mail_list;
mod motion;
mod notice_stack;
mod reader_pane;
mod settings_view;
mod shell;
mod sidebar;
mod work_pages;

use reader_pane::reader_icon;
use shell::{icon_control, toolbar_button, toolbar_icon, toolbar_toggle};

use motion::Inert;
use ui::{ControlTooltip, control, control_base, focused_control};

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
    account::{imap_provider, imap_setup},
    custom_themes::CustomThemeLibrary,
    interaction::{self, InteractionAction, InteractionPreferences, SEQUENCE_TIMEOUT_MS, Shortcut},
    mail::{
        Account, Destination, DestinationHistory, LabelScope, MailAction, MailApi, MailView,
        ResolvedPin, Snapshot, Summary, Undo, resolve_pin,
    },
    mail_date,
    reader_model::{Reader, ReaderSettings},
    settings_sections::Section,
    sidebar_layout::{
        AccentColor, AppearanceMode, Density, DesignSystem, Heading, ReaderToolbarMode,
        ReadingPane, SidebarLayout, SidebarPin, StartupView, ThemePreset, ViewportEdges,
        WindowTransparency, sidebar_file,
    },
    updates::{self, UpdateChannel, UpdateCheck, UpdateStatus},
    workspace::WorkPage,
};
use gpui::{
    App, Application, Bounds, ClickEvent, Context, CursorStyle, Div, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, NavigationDirection, Pixels, ScrollStrategy, Styled,
    TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, relative, rgb, size, uniform_list,
};

/// Cached sidebar and inbox-tab badge counts, refreshed in one pass inside
/// `rebuild_rows` so hover/scroll frames stay O(1) instead of rescanning the
/// entire mailbox on every render.
#[derive(Clone, Copy, Default)]
pub(crate) struct ViewCounts {
    pub(crate) inbox: usize,
    pub(crate) attention: usize,
    pub(crate) snoozed: usize,
    pub(crate) handled: usize,
    pub(crate) waiting_due: usize,
    pub(crate) tab_unread: [usize; MailView::INBOX.len()],
}

/// Owns one read-only inbox, its cursor, and at most one open message.
struct Inbox {
    api: MailApi,
    startup_warning: Option<&'static str>,
    snapshot: Option<Snapshot>,
    rows: Vec<usize>,
    list_rows: Vec<ListRow>,
    list_positions: Vec<usize>,
    view_counts: ViewCounts,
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
    account_buttons: [FocusHandle; 5],
    scroll: UniformListScrollHandle,
    list_width: Option<Pixels>,
    drag_start: Option<(Pixels, Pixels)>,
    body_request: u64,
    preview: bool,
    refresh_busy: bool,
    refresh_error: Option<String>,
    sync_pending: bool,
    attention_scan_pending: bool,
    attention_scan_error: Option<String>,
    status: Option<String>,
    setup: Option<AccountForm>,
    setup_pending: bool,
    view: MailView,
    action_pending: bool,
    suggestion_change_pending: bool,
    undo: Option<Undo>,
    confirm_trash: Option<(String, String)>,
    composer: Option<composer::Composer>,
    /// The composer that was just closed, still drawn while it leaves.
    closing_composer: Option<composer::Composer>,
    /// Whether the reader is wide enough for the contact rail.
    sender_rail_fits: bool,
    compose_inputs: [gpui::Entity<compose_input::ComposeInput>; 5],
    compose_from_focus: FocusHandle,
    compose_close_focus: FocusHandle,
    reader_scroll: gpui::ScrollHandle,
    _compose_subscriptions: Vec<gpui::Subscription>,
    search_input: gpui::Entity<compose_input::ComposeInput>,
    commands: commands::Commands,
    schedule_input: gpui::Entity<compose_input::ComposeInput>,
    quick_reply_open: bool,
    quick_reply_include_quote: bool,
    quick_reply_quote_preview_open: bool,
    quick_reply_input: gpui::Entity<compose_input::ComposeInput>,
    quick_reply_drafts: HashMap<(String, String), (String, bool)>,
    sender_rail_open: bool,
    sender_rail_focus: FocusHandle,
    expanded_thread_messages: HashSet<String>,
    controls: controls::Controls,
    mail_header_focus: [FocusHandle; 3],
    mail_reader_focus: [FocusHandle; 5],
    /// The sidebar account filter; `None` shows every account.
    account_filter: Option<String>,
    /// Draws the opened email on a light paper card in dark mode.
    paper: bool,
    paper_focus: FocusHandle,
    attachments: HashMap<String, AttachmentState>,
    /// The open Settings section; the working viewport shows Settings while set.
    settings_page: Option<Section>,
    settings_pages: settings::SettingsState,
    /// The open workspace page; the working viewport shows it while set.
    work_page: Option<WorkPage>,
    work: work_pages::WorkState,
    /// Whether the working viewport shows the dedicated full-page Drafts section.
    drafts_page: bool,
    drafts_state: drafts_page::DraftsState,
    sidebar: SidebarLayout,
    form: form_input::FormInput,
    #[cfg(not(target_os = "macos"))]
    mac_controls_hovered: bool,
    #[cfg(target_os = "linux")]
    linux_inset_state: Option<(gpui::Pixels, gpui::Tiling)>,
    custom_themes: CustomThemeLibrary,
    system_dark: bool,
    pending_startup_saved_view: Option<SidebarPin>,
    startup_search: Option<SidebarPin>,
    pending_unavailable_notice: bool,
    pin_editing: bool,
    pin_edit_focus: FocusHandle,
    pending_source_mail: Option<(Option<WorkPage>, String)>,
    startup_saved_views_requested: bool,
    interaction: InteractionPreferences,
    pending_sequence: Option<(String, u64)>,
    notices: notice_stack::NoticeStack,
    window_active: bool,
    update_channel: UpdateChannel,
    update_status: UpdateStatus,
    update_request: u64,
    update_focus: [FocusHandle; 3],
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
    provider: &'static str,
    fields: [String; 7],
}

/// `EMC2_GPUI_APPEARANCE=light|dark` pins the launch scheme over saved and system modes.
fn launch_appearance_override() -> Option<bool> {
    match env::var("EMC2_GPUI_APPEARANCE").as_deref() {
        Ok("dark") => Some(true),
        Ok("light") => Some(false),
        _ => None,
    }
}

fn download_dir() -> PathBuf {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|home| PathBuf::from(home).join("Downloads"))
        .filter(|path| path.is_dir())
        .unwrap_or_else(env::temp_dir)
}

/// Opacity that turning on transparency starts from, visible on any wallpaper.
const TRANSLUCENT_START_OPACITY: u8 = 60;

const REFRESH_FAILED_STATUS: &str = "Inbox refresh failed. Retrying…";

/// Clears only the transient refresh-failure warning after a subsequent
/// refresh succeeds, preserving unrelated action feedback messages.
fn clear_stale_refresh_status(status: &mut Option<String>) {
    if status.as_deref() == Some(REFRESH_FAILED_STATUS) {
        *status = None;
    }
}

/// Updates the bottom-left refresh error toast and clears any stale retry
/// text from the muted sidebar status line.
fn record_refresh_outcome(
    refresh_error: &mut Option<String>,
    status: &mut Option<String>,
    ok: bool,
) {
    clear_stale_refresh_status(status);
    if ok {
        *refresh_error = None;
    } else {
        *refresh_error = Some(REFRESH_FAILED_STATUS.into());
    }
}

/// Maps the saved startup preference to the initial view and work page.
fn initial_startup_route(
    preview: bool,
    startup: &StartupView,
) -> (MailView, Option<WorkPage>, Option<SidebarPin>) {
    if preview {
        match startup {
            StartupView::Attention => (MailView::Attention, None, None),
            StartupView::Inbox => (MailView::Primary, None, None),
            StartupView::Today => (MailView::Primary, Some(WorkPage::Today), None),
            StartupView::Saved(id) => {
                (MailView::Primary, None, Some(SidebarPin::Saved(id.clone())))
            }
        }
    } else {
        (MailView::Primary, None, None)
    }
}

/// Returns the pending startup pin only while startup navigation is still safe.
fn pending_startup_route(
    pending: Option<SidebarPin>,
    mail_page: bool,
    reader_open: bool,
    composer_open: bool,
    setup_open: bool,
    source_pending: bool,
) -> Option<SidebarPin> {
    pending.filter(|_| {
        startup_surface(mail_page, reader_open, composer_open, setup_open, source_pending)
    })
}

/// Whether startup navigation can still safely change the mail surface.
fn startup_surface(
    mail_page: bool,
    reader_open: bool,
    composer_open: bool,
    setup_open: bool,
    source_pending: bool,
) -> bool {
    mail_page && !reader_open && !composer_open && !setup_open && !source_pending
}

/// Consumes a deferred unavailable-view notice only when mail is visible.
fn take_unavailable_notice(pending: &mut bool, mail_page: bool) -> bool {
    mail_page && std::mem::take(pending)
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
    let mut opts = fs::File::options();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = opts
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
    #[cfg(target_os = "macos")]
    if result.is_ok() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let value = format!("0083;{ts:x};Emc2;");
        let _ = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", &value])
            .arg(path)
            .status();
    }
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

fn custom_themes_file(preference: &Path) -> PathBuf {
    preference.with_file_name("gpui-custom-themes.json")
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl AccountForm {
    fn new(provider: &'static str) -> Self {
        Self {
            provider,
            fields: ["", "", "", "", "993", "", "465"].map(str::to_owned),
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
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let sidebar = preference
            .as_deref()
            .and_then(|path| fs::read_to_string(sidebar_file(path)).ok())
            .map(|text| SidebarLayout::parse(&text))
            .unwrap_or_default();
        let custom_themes = preference
            .as_deref()
            .and_then(|path| fs::read_to_string(custom_themes_file(path)).ok())
            .map(|text| CustomThemeLibrary::parse_json(&text))
            .unwrap_or_default();
        theme::apply_appearance(sidebar.appearance, system_dark);
        theme::set_custom_theme(custom_themes.active_theme());
        if let Some(dark) = launch_appearance_override() {
            theme::set_dark(dark);
        }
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
                inbox.recipient_focus_changed(index, true, cx);
                cx.notify();
            }));
            compose_subscriptions.push(cx.on_blur(&field, window, move |inbox, window, cx| {
                inbox.compose_inputs[index].update(cx, |input, cx| input.blur(window, cx));
                inbox.recipient_focus_changed(index, false, cx);
            }));
            compose_subscriptions.push(cx.observe(&input, move |inbox, _, cx| {
                inbox.refresh_recipient_picker(index, cx);
                cx.notify();
            }));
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
            let query = inbox.controls.finish_search_edit();
            inbox.search_input.update(cx, |input, cx| {
                input.blur(window, cx);
                if !input.field.is_composing()
                    && input.field.committed().trim().is_empty()
                    && !query.is_empty()
                {
                    input.set_text(query.to_owned(), cx);
                }
            });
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
        let quick_reply_focus = cx.focus_handle().tab_stop(true);
        let quick_reply_input = cx.new(|_| {
            compose_input::ComposeInput::new(
                owner.clone(),
                quick_reply_focus.clone(),
                compose_input::ComposeInput::QUICK_REPLY,
            )
        });
        compose_subscriptions.push(cx.observe(&quick_reply_input, |_, _, cx| cx.notify()));
        compose_subscriptions.push(cx.on_blur(
            &quick_reply_focus,
            window,
            |inbox, window, cx| {
                inbox
                    .quick_reply_input
                    .update(cx, |input, cx| input.blur(window, cx));
            },
        ));
        let (form, form_subscriptions) = form_input::FormInput::new(window, cx);
        compose_subscriptions.extend(form_subscriptions);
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
        compose_subscriptions.push(cx.observe_window_activation(window, |inbox, window, _| {
            inbox.window_active = window.is_window_active();
            if !inbox.window_active {
                inbox.release_recipient_hide_key(None);
            }
            // The system setting can change while the app is in the background.
            theme::refresh_reduced_motion();
        }));
        compose_subscriptions.push(cx.observe_window_appearance(window, |inbox, window, cx| {
            let dark = matches!(
                window.appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            );
            if inbox.system_dark != dark {
                inbox.system_dark = dark;
                if inbox.sidebar.appearance.mode == AppearanceMode::System
                    && launch_appearance_override().is_none()
                {
                    theme::apply_appearance(inbox.sidebar.appearance, dark);
                    cx.refresh_windows();
                }
            }
        }));
        let saved_images = preference
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .is_none_or(|value| value != "off");
        let interaction = interaction::load_interaction(preference.as_deref());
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
                        record_refresh_outcome(&mut inbox.refresh_error, &mut inbox.status, true);
                        inbox.apply_snapshot(snapshot, cx);
                    }
                    Err(error) => {
                        eprintln!("INBOX_ERROR {error}");
                        inbox.load_error = Some(error.to_string());
                        record_refresh_outcome(&mut inbox.refresh_error, &mut inbox.status, false);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        let (initial_view, initial_work_page, pending_startup_saved_view) =
            initial_startup_route(preview, &sidebar.inbox.startup);
        // The Windows tray names the email whose notification was clicked. It
        // wins over a saved view, which would close it again.
        let clicked_mail = env::var("EMC2_OPEN_MAIL").ok();
        let pending_startup_saved_view =
            pending_startup_saved_view.filter(|_| clicked_mail.is_none());
        updates::signal_update_ready();
        let mut inbox = Self {
            api,
            startup_warning,
            snapshot: None,
            rows: Vec::new(),
            list_rows: Vec::new(),
            list_positions: Vec::new(),
            view_counts: ViewCounts::default(),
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
            account_buttons: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            scroll: UniformListScrollHandle::new(),
            list_width: None,
            drag_start: None,
            body_request: 0,
            preview,
            refresh_busy: false,
            refresh_error: None,
            sync_pending: false,
            attention_scan_pending: false,
            attention_scan_error: None,
            status: None,
            setup: None,
            setup_pending: false,
            view: initial_view,
            action_pending: false,
            suggestion_change_pending: false,
            undo: None,
            confirm_trash: None,
            composer: None,
            closing_composer: None,
            sender_rail_fits: true,
            compose_inputs,
            compose_from_focus: cx.focus_handle().tab_stop(true),
            compose_close_focus: cx.focus_handle().tab_stop(true),
            reader_scroll: gpui::ScrollHandle::new(),
            _compose_subscriptions: compose_subscriptions,
            search_input,
            commands,
            schedule_input,
            quick_reply_open: false,
            quick_reply_include_quote: true,
            quick_reply_quote_preview_open: false,
            quick_reply_input,
            quick_reply_drafts: HashMap::new(),
            sender_rail_open: true,
            sender_rail_focus: cx.focus_handle().tab_stop(true),
            expanded_thread_messages: HashSet::new(),
            controls: controls::Controls::new(initial_view),
            mail_header_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            mail_reader_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            account_filter: None,
            paper: false,
            paper_focus: cx.focus_handle().tab_stop(true),
            attachments: HashMap::new(),
            settings_page: None,
            settings_pages: settings::SettingsState::new(),
            work_page: initial_work_page,
            work: work_pages::WorkState::new(now_millis()),
            drafts_page: false,
            drafts_state: drafts_page::DraftsState::default(),
            sidebar,
            form,
            #[cfg(not(target_os = "macos"))]
            mac_controls_hovered: false,
            #[cfg(target_os = "linux")]
            linux_inset_state: None,
            custom_themes,
            system_dark,
            pending_startup_saved_view,
            startup_search: None,
            pending_unavailable_notice: false,
            pin_editing: false,
            pin_edit_focus: cx.focus_handle().tab_stop(true),
            pending_source_mail: clicked_mail.map(|id| (initial_work_page, id)),
            startup_saved_views_requested: false,
            interaction,
            pending_sequence: None,
            notices: notice_stack::NoticeStack::new(),
            window_active: window.is_window_active(),
            update_channel,
            update_status: UpdateStatus::Idle,
            update_request: 0,
            update_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            rail_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        };
        if preview && let Some(page) = inbox.work_page {
            inbox.load_work_if_needed(page, cx);
        }
        inbox.watch_notice_clicks(window, cx);
        inbox
    }

    fn apply_snapshot(&mut self, mut next: Snapshot, cx: &mut Context<Self>) {
        let arrived = std::mem::take(&mut next.mail_arrivals);
        let arrived = self.notices.arrivals.fresh(next.unread_arrivals, arrived);
        let (selected, opened) = self.row_identities();
        let prev_open_key = self.open_message_key();
        let mail_changed = self
            .snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.mail_cursor != next.mail_cursor);
        let prev_triage_scan = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.attention_triage.last_scan_at);
        if next.attention_triage.last_error.is_none()
            && next.attention_triage.last_scan_at.is_some()
            && next.attention_triage.last_scan_at != prev_triage_scan
        {
            self.attention_scan_error = None;
        }
        let removed_accounts: HashSet<String> = self
            .snapshot
            .as_ref()
            .map(|snapshot| {
                let next_ids: HashSet<_> = next
                    .accounts
                    .iter()
                    .map(|account| account.id.as_str())
                    .collect();
                snapshot
                    .accounts
                    .iter()
                    .map(|account| account.id.clone())
                    .filter(|id| !next_ids.contains(id.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.merge(next);
        } else {
            self.snapshot = Some(next);
        }
        self.prune_disconnected_suggestions(&removed_accounts, cx);
        if self.active_pin_unavailable() {
            // Rows still refer to the old snapshot. Save by its original account and message.
            if let Some(key) = prev_open_key {
                self.stash_quick_reply_draft_for(key, cx);
            }
            self.open = None;
            self.invalidate_active_pin(cx);
        } else {
            self.rebuild_rows(selected, opened, prev_open_key, cx);
        }
        if let Some((origin_page, id)) = self.pending_source_mail.take()
            && self.work_page == origin_page
            && self.settings_page.is_none()
            && !self.drafts_page
        {
            self.open_source_mail_by_id(&id, cx);
        }
        self.announce_mail(arrived, cx);
        if mail_changed {
            self.refresh_search(cx);
        }
        if self.preview
            && let Some(page) = self.work_page
        {
            self.load_work_if_needed(page, cx);
        }
        if self.preview
            && self.drafts_page
            && !self.drafts_state.loading
            && !self.drafts_state.busy
            && (!self.drafts_state.loaded || self.drafts_state.has_active_outbox())
        {
            self.refresh_drafts_page(cx);
        }
        if self.preview
            && !self.startup_saved_views_requested
            && (!self.sidebar.inbox.pinned_views.is_empty()
                || self.pending_startup_saved_view.is_some())
        {
            self.startup_saved_views_requested = true;
            self.fetch_saved_views(cx);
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
        prev_open_key: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if self
            .account_filter
            .as_ref()
            .is_some_and(|id| !snapshot.accounts.iter().any(|account| &account.id == id))
            && !self.controls.current_destination_is_pin()
        {
            self.account_filter = None;
            self.controls.clear_missing_account();
        }
        let snapshot = self.snapshot.as_ref().unwrap();
        let now = now_millis();
        let attention_ids: HashSet<&str> = if snapshot.attention_triage.configured {
            snapshot
                .attention_triage
                .items
                .iter()
                .map(|item| item.mail_id.as_str())
                .collect()
        } else {
            HashSet::new()
        };
        let mut counts = ViewCounts::default();
        for mail in &snapshot.messages {
            let inbox_tab = MailView::INBOX.iter().position(|tab| tab.includes(mail, now));
            if mail.unread
                && self.in_unified_inbox(mail)
                && let Some(index) = inbox_tab
            {
                counts.tab_unread[index] += 1;
            }
            if self.in_account_scope(mail) {
                if inbox_tab.is_some() && self.in_unified_inbox(mail) {
                    counts.inbox += 1;
                }
                if MailView::Attention.includes(mail, now)
                    && attention_ids.contains(mail.id.as_str())
                {
                    counts.attention += 1;
                }
                if MailView::Snoozed.includes(mail, now) {
                    counts.snoozed += 1;
                }
                if MailView::Handled.includes(mail, now) {
                    counts.handled += 1;
                }
            }
        }
        counts.waiting_due = snapshot
            .reply_reminders
            .iter()
            .filter(|reminder| reminder.due(now))
            .count();
        self.view_counts = counts;
        let waiting: HashSet<usize> = if self.view == MailView::Waiting {
            snapshot
                .reply_reminders
                .iter()
                .filter(|reminder| reminder.waiting())
                .filter_map(|reminder| reminder.source_in(&snapshot.messages))
                .collect()
        } else {
            HashSet::new()
        };
        self.rows = (0..snapshot.messages.len())
            .filter(|&index| {
                let mail = &snapshot.messages[index];
                self.in_account_scope(mail)
                    && (self.view.inbox_tab().is_none() || self.in_unified_inbox(mail))
                    && if self.view == MailView::Waiting {
                        waiting.contains(&index)
                            && self.controls.includes(MailView::Cached, mail, now)
                    } else if self.view == MailView::Attention {
                        ((self.controls.current_destination_is_pin() && self.controls.is_searching())
                            || attention_ids.contains(mail.id.as_str()))
                            && self.controls.includes(MailView::Attention, mail, now)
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
                    if let Some(key) = prev_open_key {
                        self.stash_quick_reply_draft_for(key, cx);
                    }
                    self.open = None;
                    self.open_row(row, cx);
                } else {
                    self.open = Some(row);
                }
            } else {
                if let Some(key) = prev_open_key {
                    self.stash_quick_reply_draft_for(key, cx);
                }
                self.open = None;
                self.close_reader(cx);
            }
        }
    }

    fn in_account_scope(&self, mail: &Summary) -> bool {
        self.account_filter
            .as_deref()
            .is_none_or(|id| id == mail.account_id.as_str())
    }

    fn in_unified_inbox(&self, mail: &Summary) -> bool {
        self.sidebar
            .inbox
            .includes_inbox_account(self.account_filter.as_deref(), &mail.account_id)
    }

    pub(crate) fn refresh_inbox_scope(&mut self, cx: &mut Context<Self>) {
        let (selected, opened) = self.row_identities();
        let prev_open_key = self.open_message_key();
        self.rebuild_rows(selected, opened, prev_open_key, cx);
    }

    fn cancel_pending_startup(&mut self) {
        self.pending_startup_saved_view = None;
        self.startup_search = None;
    }

    fn resolve_sidebar_pin(&self, pin: &SidebarPin) -> Option<ResolvedPin> {
        let snapshot = self.snapshot.as_ref()?;
        let views = self.settings_pages.saved_views.as_deref().unwrap_or(&[]);
        resolve_pin(pin, views, snapshot)
    }

    fn active_pin_unavailable(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            self.controls
                .current_destination()
                .unavailable_pin(self.settings_pages.saved_views.as_deref(), snapshot)
        })
    }

    pub(crate) fn resolved_sidebar_pins(&self) -> Vec<ResolvedPin> {
        self.sidebar
            .inbox
            .pinned_views
            .iter()
            .filter_map(|pin| self.resolve_sidebar_pin(pin))
            .collect()
    }

    fn reset_route_input(&mut self, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.controls.reset_route_filters();
    }

    fn take_pending_startup(&mut self) -> Option<SidebarPin> {
        pending_startup_route(
            self.pending_startup_saved_view.take(),
            self.mail_page(),
            self.open.is_some(),
            self.composer.is_some(),
            self.setup.is_some(),
            self.pending_source_mail.is_some(),
        )
    }

    fn reset_inbox_route(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending_startup();
        self.controls
            .replace_current_destination(Destination::Folder(MailView::Primary, None));
        self.controls.clear_checked();
        self.account_filter = None;
        self.reset_route_input(cx);
    }

    fn unavailable_notice(&mut self, cx: &mut Context<Self>) {
        self.failure_notice(
            "View unavailable",
            "Opened Inbox because the selected view, account or label is unavailable.".into(),
            cx,
        );
    }

    fn fallback_to_inbox(&mut self, cx: &mut Context<Self>) {
        self.reset_inbox_route(cx);
        self.display_view(MailView::Primary, cx);
        self.unavailable_notice(cx);
    }

    fn invalidate_active_pin(&mut self, cx: &mut Context<Self>) {
        self.reset_inbox_route(cx);
        self.reset_mail_view(MailView::Primary, cx);
        self.pending_unavailable_notice = true;
        self.show_pending_unavailable_notice(cx);
    }

    pub(crate) fn invalidate_deleted_pin(&mut self, pin: &SidebarPin, cx: &mut Context<Self>) {
        if !self.controls.affected_by_deletion(pin) {
            return;
        }
        self.invalidate_active_pin(cx);
    }

    pub(crate) fn show_pending_unavailable_notice(&mut self, cx: &mut Context<Self>) {
        let mail_page = self.mail_page();
        if take_unavailable_notice(&mut self.pending_unavailable_notice, mail_page) {
            self.unavailable_notice(cx);
        }
    }

    pub(crate) fn apply_startup_saved_view_if_pending(&mut self, cx: &mut Context<Self>) {
        let Some(pin) = self.take_pending_startup() else {
            return;
        };
        let Some(resolved) = self.resolve_sidebar_pin(&pin) else {
            self.fallback_to_inbox(cx);
            return;
        };
        self.controls
            .replace_current_destination(Destination::Pin(pin.clone(), None));
        self.open_resolved_pin(resolved, cx);
        self.startup_search = self.controls.is_searching().then_some(pin);
    }

    /// Resolves scope afresh while restoring any edits made during this visit.
    fn open_resolved_pin(&mut self, resolved: ResolvedPin, cx: &mut Context<Self>) {
        self.settings_page = None;
        self.work_page = None;
        self.drafts_page = false;
        self.account_filter = resolved.account.clone();
        self.controls.reset_route_filters();
        if let Destination::Pin(_, Some(edits)) = self.controls.current_destination().clone() {
            let query = self.controls.restore_filters(edits.filters);
            self.search_input.update(cx, |input, cx| input.set_text(query, cx));
            self.refresh_search(cx);
        } else if let Some(definition) = resolved
            .saved
            .as_ref()
            .and_then(|saved| saved.definition.as_ref())
        {
            self.apply_saved_view_controls(definition, cx);
        } else {
            self.search_input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        self.controls.set_label_scope(resolved.label_scope.clone());
        self.display_view(resolved.mailbox, cx);
    }

    pub(crate) fn open_pin(&mut self, pin: SidebarPin, cx: &mut Context<Self>) {
        self.cancel_pending_startup();
        let Some(resolved) = self.resolve_sidebar_pin(&pin) else {
            self.controls.visit(Destination::Pin(pin, None));
            self.fallback_to_inbox(cx);
            return;
        };
        self.controls.visit(Destination::Pin(pin, None));
        self.open_resolved_pin(resolved, cx);
    }

    pub(crate) fn display_destination(&mut self, destination: Destination, cx: &mut Context<Self>) {
        self.cancel_pending_startup();
        if let Some((view, mut account, pinned)) = destination.folder_route() {
            if account.as_deref().is_some_and(|account| {
                !self.snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot.accounts.iter().any(|known| known.id == account)
                })
            }) {
                self.controls.clear_missing_account();
                account = None;
            }
            self.account_filter = account;
            self.reset_route_input(cx);
            self.controls.set_pinned_filter(pinned);
            if let Destination::Filtered(_, _, filters) | Destination::Pinned(_, filters) = destination {
                let query = self.controls.restore_filters(filters);
                self.search_input
                    .update(cx, |input, cx| input.set_text(query, cx));
                if self.controls.is_searching() {
                    self.refresh_search(cx);
                }
            }
            self.display_view(view, cx);
            return;
        }
        let Destination::Pin(pin, _) = destination else {
            return;
        };
        let Some(resolved) = self.resolve_sidebar_pin(&pin) else {
            self.fallback_to_inbox(cx);
            return;
        };
        self.open_resolved_pin(resolved, cx);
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
        self.cancel_pending_startup();
        let leaving_pin = self.controls.current_destination_is_pin();
        let change = self.controls.select_account(
            self.view,
            &mut self.account_filter,
            filter,
            self.drafts_page,
        );
        if leaving_pin && !self.controls.is_searching() {
            self.search_input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        match change {
            controls::AccountChange::Unchanged => {}
            controls::AccountChange::RebuildUnderDrafts => self.reset_mail_view(self.view, cx),
            controls::AccountChange::ShowMail => self.display_view(self.view, cx),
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

    pub(crate) fn save_interaction(&self) {
        if let Some(path) = &self.preference {
            let _ = interaction::save_interaction(path, &self.interaction);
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

    fn save_custom_themes(&self) -> bool {
        let Some(path) = &self.preference else {
            return true;
        };
        emc2_gpui_prototype::custom_themes::write_file_atomically(
            &custom_themes_file(path),
            &self.custom_themes.serialize_json(),
        )
        .is_ok()
    }

    fn save_appearance(&mut self, cx: &mut Context<Self>) {
        self.save_sidebar();
        cx.notify();
        cx.refresh_windows();
    }

    fn set_appearance_mode(&mut self, mode: AppearanceMode, cx: &mut Context<Self>) {
        self.sidebar.appearance.mode = mode;
        theme::apply_appearance(self.sidebar.appearance, self.system_dark);
        self.save_appearance(cx);
    }

    fn set_theme_preset(&mut self, preset: ThemePreset, cx: &mut Context<Self>) {
        self.sidebar.appearance.theme = preset;
        theme::set_preset(preset);
        if self.custom_themes.active_id.take().is_some() {
            theme::set_custom_theme(None);
            let _ = self.save_custom_themes();
        }
        self.save_appearance(cx);
    }

    fn set_design_system(&mut self, system: DesignSystem, cx: &mut Context<Self>) {
        self.sidebar.appearance.design_system = system;
        theme::set_design_system(system);
        self.save_appearance(cx);
    }

    fn set_custom_theme(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(theme) = self.custom_themes.get(&id).cloned() {
            self.custom_themes.active_id = Some(id);
            theme::set_custom_theme(Some(&theme));
            let _ = self.save_custom_themes();
            cx.refresh_windows();
        }
    }

    fn set_accent_color(&mut self, accent: AccentColor, cx: &mut Context<Self>) {
        self.sidebar.appearance.accent = accent;
        theme::set_accent(accent);
        self.save_appearance(cx);
    }

    fn set_window_transparency(
        &mut self,
        transparency: WindowTransparency,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A fully opaque frame hides the effect the user just asked for.
        if self.sidebar.appearance.transparency == WindowTransparency::Off
            && transparency != WindowTransparency::Off
            && self.sidebar.appearance.window_opacity == 100
        {
            self.sidebar.appearance.window_opacity = TRANSLUCENT_START_OPACITY;
            theme::set_window_opacity(TRANSLUCENT_START_OPACITY);
        }
        self.sidebar.appearance.transparency = transparency;
        theme::set_transparency(transparency);
        window.set_background_appearance(if theme::translucent() {
            gpui::WindowBackgroundAppearance::Blurred
        } else {
            gpui::WindowBackgroundAppearance::Opaque
        });
        self.save_appearance(cx);
    }

    fn set_window_opacity(&mut self, opacity: u8, cx: &mut Context<Self>) {
        let clamped = opacity.min(100);
        self.sidebar.appearance.window_opacity = clamped;
        theme::set_window_opacity(clamped);
        self.save_appearance(cx);
    }

    fn set_reading_pane(&mut self, reading_pane: ReadingPane, cx: &mut Context<Self>) {
        self.sidebar.appearance.reading_pane = reading_pane;
        self.save_appearance(cx);
    }

    fn set_reader_toolbar(&mut self, reader_toolbar: ReaderToolbarMode, cx: &mut Context<Self>) {
        self.sidebar.appearance.reader_toolbar = reader_toolbar;
        self.save_appearance(cx);
    }

    fn set_viewport_edges(&mut self, viewport_edges: ViewportEdges, cx: &mut Context<Self>) {
        self.sidebar.appearance.viewport_edges = viewport_edges;
        theme::set_viewport_edges(viewport_edges);
        self.save_appearance(cx);
    }

    fn set_density(&mut self, density: Density, cx: &mut Context<Self>) {
        self.sidebar.appearance.density = density;
        theme::set_density(density);
        self.save_appearance(cx);
    }

    fn toggle_animations(&mut self, cx: &mut Context<Self>) {
        self.sidebar.appearance.animations = !self.sidebar.appearance.animations;
        theme::set_animations_enabled(self.sidebar.appearance.animations);
        self.save_appearance(cx);
    }

    #[cfg(not(target_os = "macos"))]
    fn set_window_controls(
        &mut self,
        style: emc2_gpui_prototype::sidebar_layout::WindowControlsStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.appearance.window_controls != style {
            self.sidebar.appearance.window_controls = style;
            #[cfg(target_os = "linux")]
            {
                let client = matches!(
                    style,
                    emc2_gpui_prototype::sidebar_layout::WindowControlsStyle::MacOs
                );
                window.request_decorations(if client {
                    gpui::WindowDecorations::Client
                } else {
                    gpui::WindowDecorations::Server
                });
                window.set_client_inset(px(if client
                    && matches!(window.window_decorations(), gpui::Decorations::Client { .. })
                {
                    shell::LINUX_RESIZE_BORDER
                } else {
                    0.
                }));
            }
            #[cfg(not(target_os = "linux"))]
            let _ = window;
            self.save_appearance(cx);
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn toggle_window_controls_right(&mut self, cx: &mut Context<Self>) {
        self.sidebar.appearance.window_controls_right =
            !self.sidebar.appearance.window_controls_right;
        self.save_appearance(cx);
    }

    fn toggle_appearance_mode(&mut self, cx: &mut Context<Self>) {
        let next = if theme::is_dark() {
            AppearanceMode::Light
        } else {
            AppearanceMode::Dark
        };
        self.set_appearance_mode(next, cx);
    }

    /// Whether the working viewport shows mail rather than Settings, Drafts, or a workspace page.
    fn mail_page(&self) -> bool {
        self.settings_page.is_none() && self.work_page.is_none() && !self.drafts_page
    }

    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_page.take().is_none() {
            self.work_page = None;
            self.drafts_page = false;
            self.confirm_trash = None;
            self.select_settings_section(Section::Accounts, cx);
        } else {
            self.close_theme_dialog(cx);
            self.show_pending_unavailable_notice(cx);
        }
        self.focus.focus(window);
        cx.notify();
    }

    /// Opens Settings > Accounts, where the provider list starts account setup.
    fn show_account_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_none() {
            self.work_page = None;
            self.drafts_page = false;
            self.confirm_trash = None;
            self.status = None;
            self.select_settings_section(Section::Accounts, cx);
            self.focus.focus(window);
        }
        cx.notify();
    }

    fn choose_account_provider(
        &mut self,
        provider: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.setup_pending && self.composer.is_none() && imap_provider(provider).is_some() {
            self.setup = Some(AccountForm::new(provider));
            self.status = None;
            self.settings_pages.clear_feedback();
            self.focus_form_field(settings::SettingsField::Account(0), cx);
        }
        cx.notify();
    }

    fn close_account_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.setup_pending {
            self.setup = None;
            self.status = None;
            self.focus.focus(window);
        }
        cx.notify();
    }

    fn page_title(&self) -> &'static str {
        if self.settings_page.is_some() {
            "Settings"
        } else if let Some(page) = self.work_page {
            page.label()
        } else if self.drafts_page {
            "Drafts"
        } else if self.setup.is_some() {
            "Add account"
        } else if self.controls.is_searching() {
            "Search"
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

    fn open_message_key(&self) -> Option<(String, String)> {
        let row = self.open?;
        let index = *self.rows.get(row)?;
        let mail = self.snapshot.as_ref()?.messages.get(index)?;
        Some((mail.account_id.clone(), mail.id.clone()))
    }

    pub(crate) fn clear_current_quick_reply_draft(&mut self) {
        if let Some(key) = self.open_message_key() {
            self.quick_reply_drafts.remove(&key);
        }
    }

    fn stash_quick_reply_draft_for(&mut self, key: (String, String), cx: &App) {
        let text = self.quick_reply_input.read(cx).field.text.clone();
        if text.trim().is_empty() {
            self.quick_reply_drafts.remove(&key);
        } else {
            self.quick_reply_drafts
                .insert(key, (text, self.quick_reply_include_quote));
        }
    }

    fn stash_quick_reply_draft(&mut self, cx: &App) {
        if let Some(key) = self.open_message_key() {
            self.stash_quick_reply_draft_for(key, cx);
        }
    }

    fn close_reader(&mut self, cx: &App) {
        self.stash_quick_reply_draft(cx);
        self.open = None;
        self.body = None;
        self.paper = false;
        self.attachments.clear();
        self.quick_reply_open = false;
        self.quick_reply_include_quote = true;
        self.quick_reply_quote_preview_open = false;
        self.expanded_thread_messages.clear();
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
            if !self.settings.privacy && self.view != MailView::Attention {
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

    pub(crate) fn open_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.work_page = None;
        self.drafts_page = false;
        self.confirm_trash = None;
        self.select_settings_section(Section::Agents, cx);
        self.focus.focus(window);
        cx.notify();
    }

    pub(crate) fn open_reply_for_row(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = row;
        self.open_row(row, cx);
        self.quick_reply_open = true;
        self.quick_reply_input.read(cx).focus.focus(window);
        cx.notify();
    }

    pub(crate) fn scan_attention_triage(&mut self, cx: &mut Context<Self>) {
        if self.attention_scan_pending {
            return;
        }
        let Some(csrf) = self.snapshot.as_ref().map(|s| s.csrf.clone()) else {
            return;
        };
        self.attention_scan_pending = true;
        self.attention_scan_error = None;
        cx.notify();
        let api = self.api.clone();
        let account_id = self.account_filter.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.scan_attention_triage(&csrf, account_id.as_deref()) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.attention_scan_pending = false;
                match result {
                    Ok(scan) => {
                        if let Some(snapshot) = inbox.snapshot.as_mut() {
                            snapshot.attention_triage = scan.attention_triage;
                        }
                        inbox.attention_scan_error = None;
                        inbox.refresh_inbox_scope(cx);
                    }
                    Err(error) => {
                        inbox.attention_scan_error = Some(error.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reveal_mail_row(&self, row: usize, strategy: ScrollStrategy) {
        if let Some(&position) = self.list_positions.get(row) {
            self.scroll.scroll_to_item(position, strategy);
        }
    }

    fn switch_view(&mut self, view: MailView, cx: &mut Context<Self>) {
        self.cancel_pending_startup();
        if self.controls.current_destination_is_pin() {
            self.controls.leave_sidebar_pin();
            if !self.controls.is_searching() {
                self.search_input.update(cx, |input, cx| input.set_text(String::new(), cx));
            }
        } else if matches!(self.controls.current_destination(), Destination::Pinned(..))
            && !self.controls.is_searching()
        {
            self.reset_route_input(cx);
        }
        self.controls
            .visit_folder(view, self.account_filter.clone());
        self.display_view(view, cx);
    }

    fn reset_mail_view(&mut self, view: MailView, cx: &mut Context<Self>) {
        self.close_reader(cx);
        self.selected = 0;
        self.view = view;
        if self.snapshot.is_some() {
            self.rows.clear();
            self.rebuild_rows(None, None, None, cx);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn display_view(&mut self, view: MailView, cx: &mut Context<Self>) {
        self.close_theme_dialog(cx);
        self.settings_page = None;
        self.work_page = None;
        self.drafts_page = false;
        self.pending_unavailable_notice = false;
        self.reset_mail_view(view, cx);
    }

    fn activate_mail_view(
        &mut self,
        view: MailView,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_pending_startup();
        if self.view != view
            || !self.mail_page()
            || self.controls.current_destination_is_pin()
            || matches!(
                self.controls.current_destination(),
                Destination::Pinned(..)
            )
        {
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
        let subject = mail.subject.clone();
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
                match result {
                    Ok(receipt) => {
                        let undo = receipt.undo.is_some();
                        if undo {
                            inbox.undo = receipt.undo;
                        }
                        inbox.confirm_action(action, Some(subject), undo, cx);
                    }
                    Err(error) => {
                        inbox.failure_notice("Mail action not confirmed", error.to_string(), cx);
                    }
                }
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
        self.drop_confirmation();
        let api = self.api.clone();
        self.action_pending = true;
        let work = cx
            .background_executor()
            .spawn(async move { api.undo(&csrf, &undo) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.action_pending = false;
                match result {
                    Ok(()) => inbox.status = Some("Mail action undone.".into()),
                    Err(error) => {
                        inbox.failure_notice("Undo not confirmed", error.to_string(), cx);
                    }
                }
                inbox.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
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

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = &self.snapshot else {
            if self.load_error.is_some() {
                self.retry_initial_snapshot(cx);
            }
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
                    Ok(snapshot) => {
                        record_refresh_outcome(&mut inbox.refresh_error, &mut inbox.status, true);
                        inbox.apply_snapshot(snapshot, cx);
                        inbox.refresh_running_history(cx);
                    }
                    Err(_) => {
                        record_refresh_outcome(&mut inbox.refresh_error, &mut inbox.status, false);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn refresh_error_toast(&self, message: String, t: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let retry = ui::compact_button(
            "refresh-error-toast-retry",
            if self.refresh_busy {
                "Retrying…"
            } else {
                "Retry"
            },
            ui::ActionKind::Secondary,
            !self.refresh_busy,
        )
        .on_click(cx.listener(|inbox, _, _, cx| {
            if inbox.snapshot.is_some() {
                inbox.refresh(cx);
            } else {
                inbox.retry_initial_snapshot(cx);
            }
        }));
        let mut actions = div().flex().items_center().gap_1().child(retry);
        if self.snapshot.is_some() {
            let dismiss = ui::icon_button("refresh-error-toast-dismiss", "close", "Dismiss")
                .on_click(cx.listener(|inbox, _, _, cx| {
                    inbox.refresh_error = None;
                    cx.notify();
                }));
            actions = actions.child(dismiss);
        }
        ui::error_toast(
            "refresh-error-toast",
            message,
            Some(actions.into_any_element()),
            t,
        )
        .inert(self.refresh_error.is_none())
    }

    fn retry_initial_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.refresh_busy {
            return;
        }
        self.refresh_busy = true;
        let api = self.api.clone();
        let load = cx
            .background_executor()
            .spawn(async move { api.snapshot() });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |inbox, cx| {
                inbox.refresh_busy = false;
                match result {
                    Ok(snapshot) => {
                        inbox.load_error = None;
                        record_refresh_outcome(&mut inbox.refresh_error, &mut inbox.status, true);
                        inbox.apply_snapshot(snapshot, cx);
                    }
                    Err(error) => {
                        eprintln!("INBOX_ERROR {error}");
                        inbox.load_error = Some(error.to_string());
                        record_refresh_outcome(&mut inbox.refresh_error, &mut inbox.status, false);
                    }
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

    /// Typing into the inline account form, wherever Settings shows it.
    fn submit_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(snapshot), Some(form)) = (&self.snapshot, &self.setup) else {
            return;
        };
        if self.setup_pending {
            return;
        }
        let provider = form.provider;
        if let Err(error) = imap_setup(provider, &form.fields) {
            self.status = Some(error.into());
            cx.notify();
            return;
        }
        self.setup_pending = true;
        self.status = None;
        let fields = form.fields.clone();
        let api = self.api.clone();
        let csrf = snapshot.csrf.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.add_imap(&csrf, &imap_setup(provider, &fields)?) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |inbox, window, cx| {
                inbox.setup_pending = false;
                match result {
                    Ok(()) => {
                        if inbox.setup.take().is_some() {
                            inbox.focus.focus(window);
                        }
                        inbox.refresh(cx);
                        inbox.status = None;
                        inbox.settings_pages.status =
                            Some("Account connected. Sync will start automatically.".to_owned());
                    }
                    Err(_) => {
                        inbox.status = Some(
                            "Account connection could not be confirmed. Check the settings and try again."
                                .into(),
                        );
                    }
                }
                cx.notify();
            }).ok();
        }).detach();
        cx.notify();
    }

    fn open_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.cancel_pending_startup();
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
            self.stash_quick_reply_draft(cx);
            self.paper = false;
            self.attachments.clear();
            let (restored, include_quote) = self
                .quick_reply_drafts
                .remove(&(account.clone(), id.clone()))
                .unwrap_or_else(|| (String::new(), true));
            self.quick_reply_open = !restored.is_empty();
            self.quick_reply_include_quote = include_quote;
            self.quick_reply_quote_preview_open = false;
            self.quick_reply_input
                .update(cx, |input, cx| input.set_text(restored, cx));
            self.expanded_thread_messages.clear();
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
            if self.settings.privacy {
                self.notices.desktop.clear();
            }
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
        if self.update_status.is_busy() {
            return;
        }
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

    fn install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_status.is_busy() {
            return;
        }
        let update = match &self.update_status {
            UpdateStatus::Available(update) | UpdateStatus::InstallError { update, .. } => {
                update.clone()
            }
            _ => return,
        };
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if self.needs_window_close_confirmation(window, cx) {
            self.update_status = UpdateStatus::InstallError {
                update,
                message: "Save or discard your unsaved reply before installing updates.".into(),
            };
            cx.notify();
            return;
        }
        self.update_request = self.update_request.wrapping_add(1);
        let request = self.update_request;
        let version = update.version.clone();
        self.update_status = UpdateStatus::Installing {
            version: version.clone(),
            stage: updates::UpdateInstallStage::Downloading,
        };
        cx.notify();

        let stage_code = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let stage_writer = Arc::clone(&stage_code);
        let update_for_worker = update.clone();
        let outcome: Arc<
            std::sync::Mutex<Option<Result<updates::PreparedDirectUpdate, updates::UpdateError>>>,
        > = Arc::new(std::sync::Mutex::new(None));
        let outcome_writer = Arc::clone(&outcome);
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_writer = Arc::clone(&done);

        cx.background_executor()
            .spawn(async move {
                let result = updates::prepare_direct_update(&update_for_worker, move |stage| {
                    let code = match stage {
                        updates::UpdateInstallStage::Downloading => 0,
                        updates::UpdateInstallStage::Verifying => 1,
                        updates::UpdateInstallStage::Applying => 2,
                        updates::UpdateInstallStage::Restarting => 3,
                    };
                    stage_writer.store(code, std::sync::atomic::Ordering::Release);
                });
                if let Ok(mut guard) = outcome_writer.lock() {
                    *guard = Some(result);
                }
                done_writer.store(true, std::sync::atomic::Ordering::Release);
            })
            .detach();

        cx.spawn_in(window, async move |this, cx| {
            let mut last_code = 0u8;
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let code = stage_code.load(std::sync::atomic::Ordering::Acquire);
                if code != last_code {
                    last_code = code;
                    let stage = match code {
                        0 => updates::UpdateInstallStage::Downloading,
                        1 => updates::UpdateInstallStage::Verifying,
                        2 => updates::UpdateInstallStage::Applying,
                        _ => updates::UpdateInstallStage::Restarting,
                    };
                    let _ = this.update(cx, |inbox, cx| {
                        if inbox.update_request == request {
                            inbox.update_status = UpdateStatus::Installing {
                                version: version.clone(),
                                stage,
                            };
                            cx.notify();
                        }
                    });
                }
            }
            let result = outcome
                .lock()
                .ok()
                .and_then(|mut guard| guard.take())
                .unwrap_or_else(|| {
                    Err(updates::UpdateError::Install(
                        "Update task was interrupted.".into(),
                    ))
                });
            let _ = this.update_in(cx, |inbox, window, cx| {
                if inbox.update_request != request {
                    if let Ok(prepared) = result {
                        prepared.discard();
                    }
                    return;
                }
                match result {
                    Ok(prepared) => {
                        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
                        if inbox.needs_window_close_confirmation(window, cx) {
                            prepared.discard();
                            inbox.update_status = UpdateStatus::InstallError {
                                update,
                                message: "Save or discard your unsaved reply before installing updates."
                                    .into(),
                            };
                            cx.notify();
                            return;
                        }
                        let _ = window;
                        match updates::commit_direct_update(prepared) {
                            Ok(()) => {
                                inbox.update_status = UpdateStatus::Installing {
                                    version: version.clone(),
                                    stage: updates::UpdateInstallStage::Restarting,
                                };
                                cx.notify();
                                updates::request_app_quit_for_update();
                                #[cfg(target_os = "macos")]
                                window_close::allow_native_quit();
                                cx.quit();
                            }
                            Err(error) => {
                                inbox.update_status = UpdateStatus::InstallError {
                                    update,
                                    message: error.to_string(),
                                };
                                cx.notify();
                            }
                        }
                    }
                    Err(error) => {
                        inbox.update_status = UpdateStatus::InstallError {
                            update,
                            message: error.to_string(),
                        };
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn toggle_update_channel(&mut self, cx: &mut Context<Self>) {
        if self.update_status.is_busy() {
            return;
        }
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
        if self.form.editing(window)
            && !(modifiers.secondary() && matches!(event.keystroke.key.as_str(), "," | "k"))
        {
            return self.form_key(event, window, cx);
        }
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
        let search_bypass = event.keystroke.key == "tab"
            || (event.keystroke.key == "k" && modifiers.secondary() && !modifiers.alt);
        if self.preview
            && self.setup.is_none()
            && !search_bypass
            && self.search_input.read(cx).focus.is_focused(window)
            && self.search_keys(event, window, cx)
        {
            return;
        }
        if !self.mail_page() && self.composer.is_none() && !self.commands.visible() {
            if event.keystroke.key == "escape" {
                if self.setup.is_some() {
                    self.close_account_form(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if self.project_form_open() {
                    self.close_project_form(cx);
                    cx.stop_propagation();
                    return;
                }
            }
            if self.settings_key(event, cx) {
                return;
            }
            match event.keystroke.key.as_str() {
                "escape" if self.settings_page.is_some() => self.toggle_settings(window, cx),
                "escape" if self.drafts_page => self.close_drafts_page(window, cx),
                "escape" => self.close_work_page(window, cx),
                "tab" if modifiers.shift => window.focus_prev(),
                "tab" => window.focus_next(),
                _ => {
                    let binding = Shortcut::from_keystroke(
                        &event.keystroke.key,
                        event.keystroke.key_char.as_deref(),
                        modifiers.control,
                        modifiers.platform,
                        modifiers.alt,
                        modifiers.shift,
                    );
                    let is_macos = cfg!(target_os = "macos");
                    if self.preview
                        && self.interaction.matches_shortcut(
                            &binding,
                            InteractionAction::Sidebar,
                            None,
                            is_macos,
                        )
                    {
                        self.toggle_sidebar(cx);
                    } else if self.interaction.matches_shortcut(
                        &binding,
                        InteractionAction::Privacy,
                        None,
                        is_macos,
                    ) {
                        self.update_reader_settings(true, cx);
                    } else if self.preview
                        && self.interaction.matches_shortcut(
                            &binding,
                            InteractionAction::Settings,
                            None,
                            is_macos,
                        )
                    {
                        self.toggle_settings(window, cx);
                    } else if self.settings_page.is_some()
                        && self.interaction.matches_shortcut(
                            &binding,
                            InteractionAction::Back,
                            None,
                            is_macos,
                        )
                    {
                        self.settings_go_back(cx);
                    } else if self.settings_page.is_some()
                        && self.interaction.matches_shortcut(
                            &binding,
                            InteractionAction::Forward,
                            None,
                            is_macos,
                        )
                    {
                        self.settings_go_forward(cx);
                    } else if self.drafts_page
                        && self.preview
                        && self.interaction.matches_shortcut(
                            &binding,
                            InteractionAction::Compose,
                            None,
                            is_macos,
                        )
                    {
                        self.show_composer(window, cx);
                    } else {
                        return;
                    }
                }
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
            if event.keystroke.modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.composer.is_none()
            && self.quick_reply_open
            && self.quick_reply_input.read(cx).focus.is_focused(window)
        {
            let key = &event.keystroke;
            let composing = self.quick_reply_input.read(cx).field.is_composing();
            if !composing && key.key == "escape" && !key.modifiers.modified() {
                self.focus.focus(window);
                cx.notify();
            } else if !composing
                && key.key == "enter"
                && (key.modifiers.platform || key.modifiers.control)
            {
                self.send_quick_reply(window, cx);
            }
            return;
        }
        if self.preview && self.setup.is_none() && self.search_keys(event, window, cx) {
            return;
        }
        if self.composer.is_some() {
            return self.compose_shortcut(event, window, cx);
        }
        let key = &event.keystroke;
        let is_macos = cfg!(target_os = "macos");
        let binding = Shortcut::from_keystroke(
            &key.key,
            key.key_char.as_deref(),
            key.modifiers.control,
            key.modifiers.platform,
            key.modifiers.alt,
            key.modifiers.shift,
        );

        if key.key == "escape" && !key.modifiers.modified() {
            self.pending_sequence = None;
            if self.open.is_some() {
                self.close_reader(cx);
                self.reveal_mail_row(self.selected, ScrollStrategy::Center);
                self.focus.focus(window);
                cx.notify();
                return;
            }
            if !self.focus.is_focused(window) {
                self.confirm_trash = None;
                self.focus.focus(window);
                cx.notify();
                return;
            }
            if self.confirm_trash.take().is_none() {
                self.close_reader(cx);
                self.reveal_mail_row(self.selected, ScrollStrategy::Center);
            }
            cx.notify();
            return;
        }

        // Resolve any active two-key sequence prefix within SEQUENCE_TIMEOUT_MS.
        let now = now_millis();
        let active_prefix = self
            .pending_sequence
            .take()
            .and_then(|(prefix, started)| {
                (now.saturating_sub(started) <= SEQUENCE_TIMEOUT_MS).then_some(prefix)
            });

        if active_prefix.is_none()
            && self.focus.is_focused(window)
            && !key.modifiers.control
            && !key.modifiers.platform
            && !key.modifiers.alt
            && !key.modifiers.shift
            && binding.key.len() == 1
            && binding.key.as_bytes()[0].is_ascii_alphabetic()
            && self.interaction.has_sequence_prefix(&binding.key)
        {
            self.pending_sequence = Some((binding.key.clone(), now));
            return;
        }

        if let Some(action) = self.interaction.find_matching_action(
            &binding,
            active_prefix.as_deref(),
            is_macos,
        ) {
            if self.dispatch_interaction_action(action, window, cx) {
                return;
            }
        }

        if key.modifiers.modified() {
            return;
        }
        if !self.focus.is_focused(window) {
            return;
        }
        if self.preview
            && let [digit @ b'0'..=b'9'] = key.key.as_bytes()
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
        let strategy = match key.key.as_str() {
            "up" | "pageup" => {
                self.confirm_trash = None;
                self.selected = self.selected.saturating_sub(1);
                ScrollStrategy::Top
            }
            "down" | "pagedown" => {
                self.confirm_trash = None;
                self.selected = (self.selected + 1).min(self.rows.len() - 1);
                ScrollStrategy::Bottom
            }
            _ => return,
        };
        if self.open.is_some()
            && self.sidebar.appearance.reading_pane == ReadingPane::FullWidth
            && self.open != Some(self.selected)
        {
            return self.open_row(self.selected, cx);
        }
        self.reveal_mail_row(self.selected, strategy);
        cx.notify();
    }

    fn dispatch_interaction_action(
        &mut self,
        action: InteractionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            InteractionAction::Privacy => {
                self.update_reader_settings(true, cx);
                return true;
            }
            InteractionAction::Sidebar if self.preview => {
                self.toggle_sidebar(cx);
                return true;
            }
            InteractionAction::Settings if self.preview => {
                self.toggle_settings(window, cx);
                return true;
            }
            InteractionAction::Help if self.preview => {
                self.work_page = None;
                self.drafts_page = false;
                self.confirm_trash = None;
                self.select_settings_section(Section::Interaction, cx);
                self.focus.focus(window);
                return true;
            }
            InteractionAction::Back if self.preview => {
                self.move_view_history(-1, window, cx);
                return true;
            }
            InteractionAction::Forward if self.preview => {
                self.move_view_history(1, window, cx);
                return true;
            }
            InteractionAction::ReturnToList => {
                self.close_reader(cx);
                self.reveal_mail_row(self.selected, ScrollStrategy::Center);
                self.focus.focus(window);
                cx.notify();
                return true;
            }
            _ => {}
        }
        if !self.focus.is_focused(window) {
            return false;
        }
        match action {
            InteractionAction::Compose if self.preview => {
                self.show_composer(window, cx);
                true
            }
            InteractionAction::Search if self.preview => {
                self.search_input.read(cx).focus.focus(window);
                true
            }
            InteractionAction::Important if self.preview => {
                self.switch_view(MailView::Primary, cx);
                true
            }
            InteractionAction::Other if self.preview => {
                let next = match MailView::INBOX.iter().position(|tab| *tab == self.view) {
                    Some(index) => MailView::INBOX[(index + 1) % MailView::INBOX.len()],
                    None => MailView::INBOX[0],
                };
                self.switch_view(next, cx);
                true
            }
            InteractionAction::GoInbox if self.preview => {
                self.navigate_to_folder(MailView::Primary, false, cx);
                true
            }
            InteractionAction::GoSent if self.preview => {
                self.navigate_to_folder(MailView::Sent, false, cx);
                true
            }
            InteractionAction::GoDrafts if self.preview => {
                self.show_drafts(window, cx);
                true
            }
            InteractionAction::GoAll if self.preview => {
                self.navigate_to_folder(MailView::Cached, false, cx);
                true
            }
            InteractionAction::GoPinned if self.preview => {
                self.navigate_to_folder(MailView::Cached, true, cx);
                true
            }
            InteractionAction::GoSnoozed if self.preview => {
                self.navigate_to_folder(MailView::Snoozed, false, cx);
                true
            }
            InteractionAction::Teach if self.preview => {
                self.work_page = None;
                self.drafts_page = false;
                self.select_settings_section(Section::Sorting, cx);
                self.focus.focus(window);
                true
            }
            InteractionAction::Next => {
                if !self.rows.is_empty() {
                    self.confirm_trash = None;
                    self.selected = (self.selected + 1).min(self.rows.len() - 1);
                    self.reveal_mail_row(self.selected, ScrollStrategy::Bottom);
                    cx.notify();
                }
                true
            }
            InteractionAction::Previous => {
                if !self.rows.is_empty() {
                    self.confirm_trash = None;
                    self.selected = self.selected.saturating_sub(1);
                    self.reveal_mail_row(self.selected, ScrollStrategy::Top);
                    cx.notify();
                }
                true
            }
            InteractionAction::Open => {
                if !self.rows.is_empty() {
                    self.open_row(self.selected, cx);
                }
                true
            }
            InteractionAction::SelectMail => {
                if !self.rows.is_empty() {
                    self.toggle_selected_checked(cx);
                }
                true
            }
            InteractionAction::Done => {
                if !self.rows.is_empty() {
                    self.act(MailAction::Archive, cx);
                }
                true
            }
            InteractionAction::Inbox => {
                if !self.rows.is_empty() {
                    self.act(MailAction::Inbox, cx);
                }
                true
            }
            InteractionAction::Pin => {
                if let Some(mail) = self.selected_mail() {
                    let action = if mail.pinned {
                        MailAction::Unpin
                    } else {
                        MailAction::Pin
                    };
                    self.act(action, cx);
                }
                true
            }
            InteractionAction::Read => {
                if !self.rows.is_empty() {
                    self.act(MailAction::Read, cx);
                }
                true
            }
            InteractionAction::Unread => {
                if !self.rows.is_empty() {
                    self.act(MailAction::Unread, cx);
                }
                true
            }
            InteractionAction::Snooze => {
                if !self.rows.is_empty() {
                    let action = if self.view == MailView::Snoozed {
                        MailAction::Unsnooze
                    } else {
                        MailAction::Snooze {
                            until: now_millis() + 3_600_000,
                        }
                    };
                    self.act(action, cx);
                }
                true
            }
            InteractionAction::Reply => {
                if self.open == Some(self.selected) {
                    self.compose_from_reader(false, window, cx);
                }
                true
            }
            InteractionAction::ReplyAll => {
                if self.open == Some(self.selected) {
                    self.status = Some("Reply all is not available yet.".into());
                    cx.notify();
                }
                true
            }
            InteractionAction::ForwardMail => {
                if self.open == Some(self.selected) {
                    self.compose_from_reader(true, window, cx);
                }
                true
            }
            InteractionAction::Density => {
                let next = match self.sidebar.appearance.density {
                    Density::Comfortable => Density::Compact,
                    Density::Compact => Density::Comfortable,
                };
                self.set_density(next, cx);
                true
            }
            _ => false,
        }
    }
}

impl Render for Inbox {
    /// Lays out the source rail, virtual inbox, and resizable reading pane.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        motion::begin_frame();
        if self.setup.is_some()
            && !self.setup_pending
            && self.settings_page != Some(Section::Accounts)
        {
            self.setup = None;
        }
        self.sync_form_input(window, cx);
        let trash = (self.confirm_trash.is_some() || self.batch_trash()).then(|| self.batch_trash());
        let has_detail = self.has_detail_pane();
        let full_width_reader = has_detail
            && self.sidebar.appearance.reading_pane == ReadingPane::FullWidth;
        let split = has_detail && !full_width_reader;
        let list_focused = self.focus.is_focused(window);
        let list_width = self.split_list_width(window);
        let list = div()
            .when(split, |list| list.w(list_width).flex_none())
            .when(!split, |list| list.flex_1())
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .when(self.view == MailView::Attention, |list| {
                list.child(self.attention_header(cx))
            })
            .when(
                self.view.inbox_tab().is_none() && self.view != MailView::Attention,
                |list| {
                    list.child(
                        div()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(rgb(theme::palette().rule))
                            .child(self.view.label()),
                    )
                },
            )
            .when(
                self.preview
                    && self.setup.is_none()
                    && (self.view != MailView::Attention || self.controls.is_searching()),
                |list| list.child(self.batch_bar(!split, cx)),
            )
            .when(self.snapshot.is_none(), |this| {
                if let Some(error) = &self.load_error {
                    this.child(ui::empty_state(
                        "inbox",
                        "Could not load inbox",
                        error.clone(),
                    ))
                } else {
                    this.child(ui::skeleton_list("inbox-skeleton", theme::row_height(split)))
                }
            })
            .when(self.snapshot.is_some(), |this| {
                if self.rows.is_empty() {
                    if self.controls.search_pending() {
                        return this
                            .child(ui::skeleton_list("search-skeleton", theme::row_height(split)));
                    }
                    if self.view == MailView::Attention && !self.controls.has_active_filters() {
                        return this.child(self.attention_empty_state(cx));
                    }
                    if self.controls.has_active_filters() {
                        let clear = ui::compact_button(
                            "mail-empty-clear-filters",
                            "Clear filters",
                            ui::ActionKind::Secondary,
                            true,
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.clear_active_filters(cx);
                        }))
                        .into_any_element();
                        return this.child(ui::empty_state_with_actions(
                            "search",
                            "No matching messages",
                            "Try a different search or clear your active filters.",
                            [clear],
                        ));
                    }
                    let (icon, title, body) = self.view.empty_copy();
                    return this.child(ui::empty_state(icon, title, body));
                }
                let attention_view =
                    self.view == MailView::Attention && !self.controls.is_searching();
                this.child(
                    uniform_list(
                        if attention_view {
                            "attention-messages"
                        } else {
                            "messages"
                        },
                        self.list_rows.len(),
                        cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                            let today = mail_date::day(now_millis());
                            range
                                .map(|index| match this.list_rows[index] {
                                    ListRow::Mail(row) if attention_view => this
                                        .attention_row(row, split, list_focused, window, cx)
                                        .into_any_element(),
                                    ListRow::Mail(row) => this
                                        .row(row, split, list_focused, window, cx)
                                        .into_any_element(),
                                    ListRow::Date(day) => div()
                                        .w_full()
                                        .h(px(theme::row_height(split)))
                                        .flex()
                                        .items_end()
                                        .pb(px(8.))
                                        .px(px(theme::row_inset()))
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
                    .py_1p5()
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
        self.sender_rail_fits = has_detail
            && self.reader_width((!full_width_reader).then_some(list_width), window)
                >= px(theme::SENDER_RAIL_MIN_READER);
        let detail = if has_detail {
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
                let toolbar_mode = if full_width_reader {
                    self.sidebar.appearance.reader_toolbar
                } else {
                    ReaderToolbarMode::Compact
                };
                match toolbar_mode {
                    ReaderToolbarMode::Compact => {
                        reader = reader.child(
                            div()
                                .flex()
                                .items_center()
                                .flex_none()
                                .min_h(px(theme::LIST_TOOLBAR_HEIGHT))
                                .px(px(theme::row_inset()))
                                .border_b_1()
                                .border_color(rgb(theme::palette().rule))
                                .child(self.mail_controls(true, cx).flex_none())
                                .child(self.reader_navigation(cx)),
                        );
                    }
                    ReaderToolbarMode::ActionsOnly => {
                        reader = reader.child(
                            div()
                                .flex()
                                .items_center()
                                .flex_none()
                                .min_h(px(theme::LIST_TOOLBAR_HEIGHT))
                                .px(px(theme::row_inset()))
                                .border_b_1()
                                .border_color(rgb(theme::palette().rule))
                                .child(self.mail_controls(true, cx).flex_none()),
                        );
                    }
                    ReaderToolbarMode::TwoRows => {
                        reader = reader
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .flex_none()
                                    .min_h(px(theme::LIST_TOOLBAR_HEIGHT - 4.))
                                    .px(px(theme::row_inset()))
                                    .border_b_1()
                                    .border_color(rgb(theme::palette().rule))
                                    .child(self.reader_navigation(cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_none()
                                    .min_h(px(theme::LIST_TOOLBAR_HEIGHT - 4.))
                                    .px(px(theme::row_inset()))
                                    .border_b_1()
                                    .border_color(rgb(theme::palette().rule))
                                    .child(self.mail_controls(true, cx).flex_none()),
                            );
                    }
                }
            }
            reader.child(self.reader(cx))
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
            .capture_key_up(cx.listener(|inbox, event: &gpui::KeyUpEvent, _, _| {
                inbox.release_recipient_hide_key(Some(&event.keystroke.key));
            }))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|inbox, _, window, cx| {
                    if !inbox.interaction.mouse_history || !inbox.preview {
                        return;
                    }
                    if inbox.mail_page() {
                        inbox.move_view_history(-1, window, cx);
                    } else if inbox.settings_page.is_some() {
                        inbox.settings_go_back(cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|inbox, _, window, cx| {
                    if !inbox.interaction.mouse_history || !inbox.preview {
                        return;
                    }
                    if inbox.mail_page() {
                        inbox.move_view_history(1, window, cx);
                    } else if inbox.settings_page.is_some() {
                        inbox.settings_go_forward(cx);
                    }
                }),
            )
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
            .child(ui::animated_sidebar(
                self.sidebar.open,
                theme::SIDEBAR_WIDTH,
                || self.source_rail(window, cx),
            ))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.workspace_toolbar(window, cx))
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
                            .mt(px(theme::frame_gap()))
                            .mr(px(theme::frame_gap()))
                            .mb(px(theme::frame_gap()))
                            .when(!self.sidebar.open, |viewport| {
                                viewport.ml(px(theme::frame_gap()))
                            })
                            .p(px(theme::viewport_edge_inset()))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(theme::viewport_surface())
                            .when_some(self.settings_page, |viewport, section| {
                                viewport.child(motion::page("settings", self.settings_view(section, cx)))
                            })
                            .when_some(self.work_page, |viewport, page| {
                                viewport.child(motion::page(page.label(), self.work_view(page, cx)))
                            })
                            .when(self.drafts_page, |viewport| {
                                viewport.child(motion::page("drafts", self.drafts_view(cx)))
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
                                            .when(!full_width_reader, |panes| panes.child(list))
                                            .when(split, |panes| panes.child(splitter))
                                            .when(has_detail, |panes| panes.child(detail)),
                                    )
                            }),
                    )
                    .children(self.floating_composer(window, cx)),
            )
            .children(self.notice_layer(window, cx))
            .when_some(motion::held("trash-dialog", trash.as_ref(), motion::panel), |root, (batch, t)| {
                root.child(self.trash_modal(batch, t, cx))
            })
            .when(self.commands.visible(), |root| {
                root.child(self.command_palette(cx))
            })
            .when_some(
                motion::held("error-toast", self.refresh_error.as_ref(), motion::panel),
                |root, (message, t)| root.child(self.refresh_error_toast(message, t, cx)),
            )
            .child(motion::driver());
        #[cfg(not(target_os = "macos"))]
        let root = root.when_some(self.window_caption(window, cx), |root, caption| {
            root.child(caption)
        });
        #[cfg(target_os = "linux")]
        let root = {
            let (desired_inset, tiling) = match window.window_decorations() {
                gpui::Decorations::Client { tiling }
                    if self.linux_client_decorations(window) && !window.is_maximized() =>
                {
                    (px(shell::LINUX_RESIZE_BORDER), tiling)
                }
                _ => (px(0.), gpui::Tiling::default()),
            };
            if self.linux_inset_state != Some((desired_inset, tiling)) {
                window.set_client_inset(desired_inset);
                self.linux_inset_state = Some((desired_inset, tiling));
            }
            root.children(self.linux_resize_handles(window))
        };
        #[cfg(windows)]
        let root = root.when(!window.is_maximized(), |root| {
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
    let (sidecar, api, preference) = if env::var_os("EMC2_PROTOTYPE_PORT").is_some() {
        let api = match MailApi::from_launcher() {
            Ok(api) => api,
            Err(error) => {
                eprintln!("Start the GPUI window with its launcher. {error}");
                std::process::exit(1);
            }
        };
        (
            None,
            api,
            env::var_os("EMC2_PREVIEW_IMAGE_PREF").map(PathBuf::from),
        )
    } else {
        match macos_service::launch() {
            Ok(Some((sidecar, api, preference))) => (Some(sidecar), api, Some(preference)),
            Ok(None) => return,
            Err(error) => {
                eprintln!("Could not start Emc²: {error}");
                std::process::exit(1);
            }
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
    #[cfg(target_os = "macos")] sidecar: Option<macos_service::Sidecar>,
) {
    let title = env::var("EMC2_PROTOTYPE_TITLE").unwrap_or_else(|_| "Emc²".into());
    #[cfg(target_os = "macos")]
    window_close::install_native_quit_guard();
    Application::new()
        .with_assets(theme::Assets)
        .run(move |cx: &mut App| {
            #[cfg(target_os = "macos")]
            {
                let mut sidecar = sidecar;
                cx.on_app_quit(move |_| {
                    drop(sidecar.take());
                    std::future::ready(())
                })
                .detach();
            }
            theme::load_fonts(cx).expect("load bundled typefaces");
            theme::refresh_reduced_motion();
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
            let initial_appearance = preference
                .as_deref()
                .and_then(|path| fs::read_to_string(sidebar_file(path)).ok())
                .map(|text| SidebarLayout::parse(&text).appearance)
                .unwrap_or_default();
            theme::apply_appearance(initial_appearance, false);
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
                    window_decorations: Some(
                        if initial_appearance.window_controls
                            == emc2_gpui_prototype::sidebar_layout::WindowControlsStyle::MacOs
                        {
                            gpui::WindowDecorations::Client
                        } else {
                            gpui::WindowDecorations::Server
                        },
                    ),
                    #[cfg(target_os = "linux")]
                    app_id: Some("emc2".into()),
                    ..Default::default()
                },
                move |window, cx| {
                    #[cfg(target_os = "linux")]
                    {
                        linux_icon::set();
                        if initial_appearance.window_controls
                            == emc2_gpui_prototype::sidebar_layout::WindowControlsStyle::MacOs
                            && matches!(
                                window.window_decorations(),
                                gpui::Decorations::Client { .. }
                            )
                        {
                            window.set_client_inset(px(shell::LINUX_RESIZE_BORDER));
                        }
                    }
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

#[cfg(test)]
mod review_issue_tests {
    use super::*;

    #[test]
    fn clear_stale_refresh_status_clears_retry_warning_only() {
        let mut status = Some(REFRESH_FAILED_STATUS.to_owned());
        clear_stale_refresh_status(&mut status);
        assert_eq!(status, None);

        let mut action_status = Some("Project created.".to_owned());
        clear_stale_refresh_status(&mut action_status);
        assert_eq!(action_status.as_deref(), Some("Project created."));

        let mut none_status = None;
        clear_stale_refresh_status(&mut none_status);
        assert_eq!(none_status, None);
    }

    #[test]
    fn refresh_error_toast_state_sets_on_failure_and_clears_on_recovery() {
        let mut refresh_error = None;
        let mut status = Some("Synced now".to_owned());
        record_refresh_outcome(&mut refresh_error, &mut status, false);
        assert_eq!(refresh_error.as_deref(), Some(REFRESH_FAILED_STATUS));
        assert_eq!(status.as_deref(), Some("Synced now"));

        record_refresh_outcome(&mut refresh_error, &mut status, true);
        assert_eq!(refresh_error, None);
        assert_eq!(status.as_deref(), Some("Synced now"));
    }

    #[test]
    fn startup_pin_gate_accepts_pending_only_before_navigation_is_blocked() {
        let pin = Some(SidebarPin::Saved("saved-1".into()));
        assert_eq!(
            pending_startup_route(pin.clone(), true, false, false, false, false),
            pin
        );
        assert_eq!(
            pending_startup_route(None, true, false, false, false, false),
            None
        );
        for (mail_page, reader, composer, setup, source) in [
            (false, false, false, false, false),
            (true, true, false, false, false),
            (true, false, true, false, false),
            (true, false, false, true, false),
            (true, false, false, false, true),
        ] {
            assert_eq!(
                pending_startup_route(pin.clone(), mail_page, reader, composer, setup, source),
                None,
                "blocked startup state {mail_page}/{reader}/{composer}/{setup}/{source} must not navigate late"
            );
        }
    }

    #[test]
    fn pin_keyboard_activation_distinguishes_keyboard_and_pointer() {
        assert!(crate::sidebar::pin_keyboard_activation(
            &gpui::ClickEvent::Keyboard(Default::default())
        ));
        assert!(!crate::sidebar::pin_keyboard_activation(
            &gpui::ClickEvent::Mouse(Default::default())
        ));
    }

    #[test]
    fn default_startup_route_opens_today() {
        let default_startup = StartupView::default();
        assert!(
            initial_startup_route(true, &default_startup)
                == (MailView::Primary, Some(WorkPage::Today), None)
        );
        assert!(
            initial_startup_route(true, &StartupView::Attention)
                == (MailView::Attention, None, None)
        );
        assert!(
            initial_startup_route(true, &StartupView::Inbox) == (MailView::Primary, None, None)
        );
        assert!(
            initial_startup_route(true, &StartupView::Saved("v1".into()))
                == (
                    MailView::Primary,
                    None,
                    Some(SidebarPin::Saved("v1".into()))
                )
        );
    }

    #[test]
    fn deleted_pin_matches_only_direct_or_dependent_destinations() {
        let direct = Destination::Pin(SidebarPin::Saved("saved-1".into()), None);
        assert!(crate::controls::affected_by_deletion(
            &direct,
            None,
            &SidebarPin::Saved("saved-1".into())
        ));
        assert!(!crate::controls::affected_by_deletion(
            &direct,
            None,
            &SidebarPin::Saved("other".into())
        ));

        let dependent = Destination::Pin(SidebarPin::Saved("dependent".into()), None);
        let auto = LabelScope::Auto {
            account: "acc-1".into(),
            id: "auto-1".into(),
        };
        assert!(crate::controls::affected_by_deletion(
            &dependent,
            Some(&auto),
            &SidebarPin::AutoLabel("auto-1".into())
        ));
        let provider = LabelScope::Provider {
            account: "acc-1".into(),
            id: "auto-1".into(),
        };
        assert!(!crate::controls::affected_by_deletion(
            &dependent,
            Some(&provider),
            &SidebarPin::AutoLabel("auto-1".into())
        ));
        assert!(!crate::controls::affected_by_deletion(
            &Destination::Folder(MailView::Cached, None),
            Some(&auto),
            &SidebarPin::AutoLabel("auto-1".into())
        ));
    }

    #[test]
    fn unavailable_notice_is_deferred_until_mail_page_and_consumed_once() {
        let mut pending = true;
        assert!(!take_unavailable_notice(&mut pending, false));
        assert!(pending, "overlay state must not consume the deferred notice");
        assert!(take_unavailable_notice(&mut pending, true));
        assert!(!pending);
        assert!(!take_unavailable_notice(&mut pending, true));
    }
}
