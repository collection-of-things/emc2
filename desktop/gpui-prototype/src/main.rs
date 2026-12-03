//! Native inbox window for the Windows preview and memory comparison.
mod compose_input;
mod composer;
mod reader;

use std::{
    env, fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use emc2_gpui_prototype::{
    account::imap_setup,
    mail::{MailAction, MailApi, MailView, Snapshot, Summary, Undo},
    reader_model::{Reader, ReaderSettings},
};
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
    body: Option<Reader>,
    images: reader::ImageCache,
    settings: ReaderSettings,
    preference: Option<PathBuf>,
    preference_error: bool,
    image_request: Arc<AtomicBool>,
    load_error: Option<String>,
    body_error: Option<String>,
    focus: FocusHandle,
    reader_toggles: [FocusHandle; 2],
    mail_control_focus: [FocusHandle; 7],
    account_fields: [FocusHandle; 7],
    account_buttons: [FocusHandle; 5],
    scroll: UniformListScrollHandle,
    list_width: Pixels,
    drag_start: Option<(Pixels, Pixels)>,
    body_request: u64,
    reported_ready: bool,
    reported_body: Option<u64>,
    automated: bool,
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
    compose_inputs: [gpui::Entity<compose_input::ComposeInput>; 3],
    _compose_subscriptions: Vec<gpui::Subscription>,
}

struct AccountForm {
    fields: [String; 7],
    last_field: usize,
}

fn control(id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(RULE))
        .cursor_pointer()
        .hover(|button| button.bg(rgb(SELECTED)))
        .child(label)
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
        .focus(|button| button.border_color(rgb(ACCENT)))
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
    fn new(api: MailApi, window: &mut Window, cx: &mut Context<Self>) -> Self {
        #[cfg(windows)]
        {
            use raw_window_handle::HasWindowHandle;
            if let Ok(handle) = window.window_handle() {
                emc2_gpui_prototype::windows_ime::install_ime_on_key(handle);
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
        let automated = env::var_os("EMC2_PROTOTYPE_AUTOMATED").is_some();
        let preference = env::var_os("EMC2_PREVIEW_IMAGE_PREF").map(PathBuf::from);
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
            snapshot: None,
            rows: Vec::new(),
            selected: 0,
            open: None,
            body: None,
            images: Default::default(),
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
            mail_control_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            account_fields: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            account_buttons: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            scroll: UniformListScrollHandle::new(),
            list_width: px(550.),
            drag_start: None,
            body_request: 0,
            reported_ready: false,
            reported_body: None,
            automated,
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
            _compose_subscriptions: compose_subscriptions,
        }
    }

    fn apply_snapshot(&mut self, next: Snapshot, cx: &mut Context<Self>) {
        let identity = |row: usize| {
            self.rows
                .get(row)
                .and_then(|&index| self.snapshot.as_ref()?.messages.get(index))
                .map(|mail| (mail.id.clone(), mail.content_version.clone()))
        };
        let selected = identity(self.selected);
        let opened = self.open.and_then(identity);
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.merge(next);
        } else {
            self.snapshot = Some(next);
        }
        let snapshot = self.snapshot.as_ref().unwrap();
        let now = now_millis();
        self.rows = (0..snapshot.messages.len())
            .filter(|&index| self.view.includes(&snapshot.messages[index], now))
            .collect();
        self.rows.sort_by(|&a, &b| {
            let (a, b) = (&snapshot.messages[a], &snapshot.messages[b]);
            b.date.cmp(&a.date).then_with(|| a.id.cmp(&b.id))
        });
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

    fn close_reader(&mut self) {
        self.open = None;
        self.body = None;
        self.image_request.store(true, Ordering::Relaxed);
        self.images.clear();
        self.confirm_trash = None;
    }

    fn switch_view(&mut self, view: MailView, cx: &mut Context<Self>) {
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
        if !self.preview || self.action_pending {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if snapshot.syncing || self.sync_pending {
            return;
        }
        let Some(mail) = self.selected_mail() else {
            return;
        };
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

    fn mail_controls(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div()
            .px_4()
            .py_2()
            .flex()
            .flex_wrap()
            .gap_2()
            .border_b_1()
            .border_color(rgb(RULE));
        if let Some(snapshot) = &self.snapshot {
            if self.action_pending || snapshot.syncing || self.sync_pending {
                return bar.text_color(rgb(MUTED)).child(if self.action_pending {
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
                    if id == "snooze" && mail.archived {
                        continue;
                    }
                    bar = bar.child(
                        focused_control(id, label, &self.mail_control_focus[index]).on_click(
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
                    focused_control("trash", "Move to Trash", &self.mail_control_focus[3])
                        .on_click(cx.listener(|inbox, _, window, cx| {
                            inbox.mail_control_focus[3].focus(window);
                            inbox.confirm_trash = inbox
                                .selected_mail()
                                .map(|mail| (mail.id.clone(), mail.account_id.clone()));
                            cx.notify();
                        })),
                );
                if self.trash_armed(mail) {
                    bar = bar.child(
                        div()
                            .w_full()
                            .flex()
                            .gap_2()
                            .child(
                                focused_control(
                                    "confirm-trash",
                                    "Confirm Move to Trash",
                                    &self.mail_control_focus[4],
                                )
                                .on_click(cx.listener(
                                    |inbox, event: &ClickEvent, window, cx| {
                                        if event.click_count() == 1 {
                                            inbox.focus.focus(window);
                                            inbox.act(MailAction::Trash, cx);
                                        }
                                    },
                                )),
                            )
                            .child(
                                focused_control(
                                    "cancel-trash",
                                    "Cancel",
                                    &self.mail_control_focus[5],
                                )
                                .on_click(cx.listener(
                                    |inbox, _, window, cx| {
                                        inbox.mail_control_focus[3].focus(window);
                                        inbox.confirm_trash = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    );
                }
            }
        }
        if self.undo.is_some() {
            bar = bar.child(
                focused_control("undo", "Undo", &self.mail_control_focus[6]).on_click(cx.listener(
                    |inbox, _, window, cx| {
                        inbox.focus.focus(window);
                        inbox.undo_action(cx);
                    },
                )),
            );
        }
        bar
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
                            "Complete synthetic sign-in in your browser.".into()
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

    fn account_form(&self, cx: &mut Context<Self>) -> Div {
        let form = self.setup.as_ref().unwrap();
        let labels = [
            "Email",
            "Password",
            "Username (optional)",
            "IMAP server",
            "IMAP port",
            "SMTP server",
            "SMTP port",
        ];
        div().flex_1().min_w_0().bg(rgb(PANE)).child(
            div()
                .id("account-setup")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Add a synthetic account"),
                )
                .children(labels.into_iter().enumerate().map(|(i, label)| {
                    let value = if i == 1 {
                        "•".repeat(form.fields[i].chars().count())
                    } else {
                        form.fields[i].clone()
                    };
                    div().mt_2().child(label).child(
                        div()
                            .id(("account-field", i))
                            .min_h(px(32.))
                            .px_2()
                            .py_1()
                            .border_1()
                            .track_focus(&self.account_fields[i])
                            .border_color(rgb(RULE))
                            .focus(|field| field.border_color(rgb(ACCENT)))
                            .child(value)
                            .on_click(cx.listener(move |inbox, _, window, cx| {
                                if let Some(form) = &mut inbox.setup {
                                    form.last_field = i;
                                }
                                inbox.account_fields[i].focus(window);
                                cx.notify();
                            })),
                    )
                }))
                .child(
                    div().mt_3().flex().gap_2().children(
                        [
                            (
                                "imap-connect",
                                if self.setup_pending {
                                    "Connecting…"
                                } else {
                                    "Connect IMAP"
                                },
                            ),
                            ("google-connect", "Connect Google"),
                            ("account-close", "Close"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(index, (id, label))| {
                            focused_control(id, label, &self.account_buttons[index + 2]).on_click(
                                cx.listener(move |inbox, _, window, cx| match id {
                                    "account-close" => {
                                        inbox.setup = None;
                                        inbox.focus.focus(window);
                                        cx.notify();
                                    }
                                    _ => inbox.submit_setup(id == "google-connect", window, cx),
                                }),
                            )
                        }),
                    ),
                )
                .when_some(self.status.as_ref(), |form, status| {
                    form.child(div().mt_2().child(status.clone()))
                }),
        )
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

    /// Keeps keyboard selection in the visible range and opens or closes the reader.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.automated {
            return;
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
                } else if key.modifiers.control && key.key == "a" {
                    value.clear();
                } else {
                    let text = if key.modifiers.control && key.key == "v" {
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
            "enter" => return self.open_row(self.selected, cx),
            "escape" => {
                if self.confirm_trash.take().is_none() {
                    self.close_reader();
                }
                return cx.notify();
            }
            "e" if self.view != MailView::Done => return self.act(MailAction::Archive, cx),
            "v" if self.view == MailView::Done => return self.act(MailAction::Inbox, cx),
            "b" if self.view != MailView::Done => {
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
        let hidden = self.settings.privacy;
        let sender = if hidden {
            "••••••••".into()
        } else {
            message.sender.clone()
        };
        let initial = sender.chars().next().unwrap_or(' ').to_string();
        let subject = if hidden {
            "••••••••".into()
        } else {
            message.subject.clone()
        };
        let preview = if hidden {
            String::new()
        } else {
            message.preview.clone()
        };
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
                inbox.confirm_trash = None;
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
        let content =
            match (self.open, &self.snapshot) {
                (Some(row), Some(snapshot)) => {
                    let message = &snapshot.messages[self.rows[row]];
                    let body = self.body.as_ref();
                    let content = body.map(|body| reader::content(body, &self.images));
                    if let Some((_, formatted)) = &content {
                        if self.reported_body != Some(self.body_request) {
                            self.reported_body = Some(self.body_request);
                            let id = message.id.clone();
                            let formatted = *formatted;
                            window.on_next_frame(move |_, _| {
                                eprintln!("READER_READY {id} {formatted}")
                            });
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
                                .child(body.map(|body| body.subject.clone()).unwrap_or_default()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(
                                    body.map(|body| body.sender.clone()).unwrap_or_default(),
                                ))
                                .child(div().text_color(rgb(MUTED)).child(
                                    body.map(|body| body.address.clone()).unwrap_or_default(),
                                )),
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
            .children(
                MailView::ALL
                    .into_iter()
                    .filter(|view| self.preview || *view == MailView::Primary)
                    .map(|view| {
                        control(view.label(), view.label())
                            .when(self.view == view, |row| row.bg(rgb(SELECTED)))
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                if inbox.preview && inbox.view != view {
                                    inbox.switch_view(view, cx);
                                }
                            }))
                    }),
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
                    let label = if self.settings.privacy {
                        "••••••••".into()
                    } else {
                        account.name.as_ref().unwrap_or(&account.email).clone()
                    };
                    div().px_2().py_1().child(label).when_some(
                        account
                            .sync_status
                            .as_deref()
                            .or(account.error.as_ref().map(|_| "Sync failed")),
                        |row, status| {
                            row.child(div().text_color(rgb(MUTED)).child(status.to_owned()))
                        },
                    )
                }))
            })
            .when(self.preview && self.snapshot.is_some(), |sidebar| {
                let running =
                    self.sync_pending || self.snapshot.as_ref().is_some_and(|state| state.syncing);
                sidebar
                    .child(
                        composer::compose_button("compose", "Compose / Outbox").on_click(
                            cx.listener(|inbox, _, window, cx| {
                                inbox.show_composer(window, cx);
                            }),
                        ),
                    )
                    .child(
                        focused_control("account-add", "Add account", &self.account_buttons[0])
                            .on_click(cx.listener(|inbox, _, window, cx| {
                                if !inbox.setup_pending && inbox.composer.is_none() {
                                    inbox.setup = Some(AccountForm::new());
                                    inbox.status = None;
                                    inbox.account_fields[0].focus(window);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        focused_control(
                            "sync",
                            if running { "Syncing…" } else { "Sync" },
                            &self.account_buttons[1],
                        )
                        .on_click(cx.listener(|inbox, _, window, cx| {
                            inbox.account_buttons[1].focus(window);
                            inbox.start_sync(cx);
                        })),
                    )
                    .when_some(self.status.as_ref(), |sidebar, status| {
                        sidebar.child(
                            div()
                                .px_2()
                                .text_size(px(12.))
                                .text_color(rgb(MUTED))
                                .child(status.clone()),
                        )
                    })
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
                            .child(self.view.label()),
                    )
                    .when(self.snapshot.is_some(), |this| {
                        this.child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(format!("{} messages", self.rows.len())),
                        )
                    }),
            )
            .when(
                self.preview && self.setup.is_none() && self.composer.is_none(),
                |list| list.child(self.mail_controls(cx)),
            )
            .when(!self.automated, |list| {
                list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(RULE))
                        .children(
                            [
                                (
                                    true,
                                    if self.settings.privacy {
                                        "Privacy: on"
                                    } else {
                                        "Privacy: off"
                                    },
                                ),
                                (
                                    false,
                                    if self.settings.images() {
                                        "Images: on"
                                    } else {
                                        "Images: off"
                                    },
                                ),
                            ]
                            .map(|(privacy, label)| {
                                let focus = &self.reader_toggles[usize::from(!privacy)];
                                div()
                                    .id(if privacy {
                                        "privacy-toggle"
                                    } else {
                                        "image-toggle"
                                    })
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .track_focus(focus)
                                    .border_color(rgb(if focus.is_focused(window) {
                                        ACCENT
                                    } else {
                                        RULE
                                    }))
                                    .hover(|control| control.bg(rgb(SELECTED)))
                                    .cursor_pointer()
                                    .child(label)
                                    .on_click(cx.listener(move |inbox, _, window, cx| {
                                        inbox.reader_toggles[usize::from(!privacy)].focus(window);
                                        inbox.update_reader_settings(privacy, cx);
                                    }))
                            }),
                        )
                        .when(self.preference_error, |tools| {
                            tools.child(
                                div()
                                    .text_color(rgb(MUTED))
                                    .child("Image preference could not be saved."),
                            )
                        }),
                )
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
            .child(if self.composer.is_some() {
                self.compose_pane(window, cx)
            } else if self.setup.is_some() {
                self.account_form(cx)
            } else {
                self.reader(window)
            })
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
        compose_input::bind_keys(cx);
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
