//! Native GPUI Settings editors backed by the Rust mail service.

use std::collections::{BTreeMap, BTreeSet};

use emc2_gpui_prototype::{
    mail::{
        AgentGrant, ComposePreferences, InboxAutopilot, LogoSyncResult, McpSettings,
        MessageTemplate, PhoneAccessStatus, SavedView,
    },
    settings_sections::Section,
    sidebar_layout::NotificationScope,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, ElementId, FontWeight, KeyDownEvent, SharedString,
    div, prelude::*, px, rgb,
};

use crate::{
    Inbox, keep_pointer_focus, now_millis, segment, setting_row, settings_card, switch, theme,
};

const AUTOPILOT_TABS: [(&str, &str); 5] = [
    ("social", "Social"),
    ("promotions", "Promotions"),
    ("newsletters", "Newsletters"),
    ("transactions", "Transactions"),
    ("updates", "Updates"),
];

const RULE_OTHER_TABS: [(&str, &str); 5] = [
    ("promotions", "Promotions"),
    ("newsletters", "Newsletters"),
    ("updates", "Updates"),
    ("social", "Social"),
    ("transactions", "Transactions"),
];

const JEV_PROVIDERS: [(&str, &str); 3] = [
    ("typesafe", "Typesafe"),
    ("vercel", "Vercel"),
    ("openrouter", "OpenRouter"),
];

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum SettingsField {
    Signature(String),
    TemplateName,
    TemplateSubject,
    TemplateBody,
    SavedViewRename,
    RuleSender,
    RuleInstruction,
    AgentName,
    GoogleClientId,
    GoogleClientSecret,
    JevApiKey,
}

impl SettingsField {
    fn multiline(&self) -> bool {
        matches!(self, Self::Signature(_) | Self::TemplateBody)
    }

    fn max_chars(&self) -> usize {
        match self {
            Self::TemplateBody => 50_000,
            Self::Signature(_) => 10_000,
            Self::GoogleClientId | Self::GoogleClientSecret | Self::JevApiKey => 2_000,
            Self::TemplateSubject => 998,
            Self::RuleInstruction => 500,
            Self::RuleSender => 320,
            Self::TemplateName | Self::SavedViewRename | Self::AgentName => 80,
        }
    }
}

#[derive(Clone, Debug)]
enum ComposeSaveKind {
    UndoDelay,
    Signature(String),
    Template,
    DeleteTemplate(String),
}

#[derive(Clone, Debug)]
pub(crate) struct TemplateDraft {
    pub id: Option<String>,
    pub name: String,
    pub subject: String,
    pub body: String,
}

#[derive(Clone, Debug)]
pub(crate) struct SavedViewRename {
    pub id: String,
    pub revision: u64,
    pub name: String,
}

#[derive(Clone, Debug)]
pub(crate) struct RuleDraft {
    pub account_id: Option<String>,
    pub sender: String,
    pub instruction: String,
    pub important: bool,
    pub tab: &'static str,
    pub relevance: u8,
    pub apply_existing: bool,
}

impl Default for RuleDraft {
    fn default() -> Self {
        Self {
            account_id: None,
            sender: String::new(),
            instruction: String::new(),
            important: true,
            tab: "promotions",
            relevance: 2,
            apply_existing: false,
        }
    }
}

pub(crate) struct SettingsState {
    pub active_field: Option<SettingsField>,
    pub busy: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    // Templates & signatures
    pub signature_drafts: BTreeMap<String, String>,
    pub editing_template: Option<TemplateDraft>,
    // Inbox saved views
    pub saved_views: Option<Vec<SavedView>>,
    pub saved_views_loading: bool,
    pub renaming_view: Option<SavedViewRename>,
    // Sorting rules
    pub rule_draft: RuleDraft,
    // Sender logos
    pub logo_sync: Option<LogoSyncResult>,
    // AI & agents
    pub mcp: Option<McpSettings>,
    pub mcp_loading: bool,
    pub grants: Option<Vec<AgentGrant>>,
    pub grants_loading: bool,
    pub new_agent_name: String,
    pub new_agent_accounts: BTreeSet<String>,
    // Google & connections
    pub google_client_id: String,
    pub google_client_id_seeded: bool,
    pub google_client_secret: String,
    pub jev_provider: String,
    pub jev_provider_seeded: bool,
    pub jev_api_key: String,
    // Phone access
    pub phone_access: Option<PhoneAccessStatus>,
    pub phone_loading: bool,
}

impl SettingsState {
    pub(crate) fn new() -> Self {
        Self {
            active_field: None,
            busy: false,
            status: None,
            error: None,
            signature_drafts: BTreeMap::new(),
            editing_template: None,
            saved_views: None,
            saved_views_loading: false,
            renaming_view: None,
            rule_draft: RuleDraft::default(),
            logo_sync: None,
            mcp: None,
            mcp_loading: false,
            grants: None,
            grants_loading: false,
            new_agent_name: String::new(),
            new_agent_accounts: BTreeSet::new(),
            google_client_id: String::new(),
            google_client_id_seeded: false,
            google_client_secret: String::new(),
            jev_provider: "typesafe".to_owned(),
            jev_provider_seeded: false,
            jev_api_key: String::new(),
            phone_access: None,
            phone_loading: false,
        }
    }

    pub(crate) fn clear_feedback(&mut self) {
        self.status = None;
        self.error = None;
        self.active_field = None;
    }
}

fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    enabled: bool,
) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id.into()))
        .h(px(28.))
        .px_3()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .text_size(px(theme::PREVIEW_SIZE))
        .font_weight(FontWeight::MEDIUM)
        .tab_index(0)
        .focus(theme::focus_ring)
        .when(primary, |btn| {
            btn.border_color(rgb(palette.primary))
                .bg(rgb(palette.primary))
                .text_color(rgb(palette.primary_ink))
        })
        .when(!primary, |btn| {
            btn.border_color(rgb(palette.control_border))
                .bg(rgb(palette.raised))
                .text_color(rgb(palette.ink))
                .when(enabled, |btn| {
                    btn.hover(|btn| btn.bg(rgb(palette.selected)))
                })
        })
        .when(enabled, |btn| btn.cursor_pointer())
        .when(!enabled, |btn| btn.opacity(0.55))
        .child(label.into())
}

fn pill(label: impl Into<SharedString>, active: bool) -> Div {
    let palette = theme::palette();
    div()
        .h(px(22.))
        .px_2()
        .flex_none()
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(if active {
            palette.selected
        } else {
            palette.soft
        }))
        .text_size(px(theme::META_SIZE + 1.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if active {
            palette.accent
        } else {
            palette.muted
        }))
        .child(label.into())
}

fn toggle_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    keep_pointer_focus(div().id(id.into()))
        .h(px(28.))
        .px_3()
        .flex()
        .items_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(rgb(if selected {
            palette.accent
        } else {
            palette.control_border
        }))
        .bg(rgb(if selected {
            palette.selected
        } else {
            palette.raised
        }))
        .text_size(px(theme::PREVIEW_SIZE))
        .font_weight(if selected {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(rgb(if selected { palette.ink } else { palette.muted }))
        .cursor_pointer()
        .tab_index(0)
        .focus(theme::focus_ring)
        .child(label.into())
}

fn section_heading(title: &'static str) -> Div {
    let palette = theme::palette();
    div()
        .pt_2()
        .text_size(px(theme::PREVIEW_SIZE))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette.muted))
        .child(title)
}

fn mask_secret(value: &str) -> String {
    let count = value.chars().count();
    if count == 0 {
        String::new()
    } else {
        "•".repeat(count.min(24))
    }
}

impl Inbox {
    pub(crate) fn select_settings_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.settings_page = Some(section);
        self.settings_pages.clear_feedback();
        self.load_settings_section(section, cx);
        cx.notify();
    }

    pub(crate) fn load_settings_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if !self.preview {
            return;
        }
        match section {
            Section::Templates => {
                if let Some(snapshot) = &self.snapshot {
                    for account in &snapshot.accounts {
                        self.settings_pages
                            .signature_drafts
                            .entry(account.id.clone())
                            .or_insert_with(|| {
                                snapshot
                                    .compose_preferences
                                    .signatures
                                    .get(&account.id)
                                    .cloned()
                                    .unwrap_or_default()
                            });
                    }
                }
            }
            Section::Inbox => {
                self.fetch_saved_views(cx);
            }
            Section::Agents => {
                self.fetch_mcp_settings(cx);
                self.fetch_agent_grants(cx);
            }
            Section::Connections => {
                if let Some(snapshot) = &self.snapshot {
                    if !self.settings_pages.google_client_id_seeded {
                        self.settings_pages.google_client_id =
                            snapshot.google_client_id.clone().unwrap_or_default();
                        self.settings_pages.google_client_id_seeded = true;
                    }
                    if !self.settings_pages.jev_provider_seeded {
                        if !snapshot.jev_provider.is_empty() {
                            self.settings_pages.jev_provider = snapshot.jev_provider.clone();
                        }
                        self.settings_pages.jev_provider_seeded = true;
                    }
                }
            }
            Section::PhoneAccess => {
                self.fetch_phone_access(cx);
            }
            _ => {}
        }
    }

    pub(crate) fn settings_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.settings_page.is_none() {
            return false;
        }
        let Some(field) = self.settings_pages.active_field.clone() else {
            return false;
        };
        let key = &event.keystroke;
        if key.key == "escape" {
            self.settings_pages.active_field = None;
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        if key.key == "tab" {
            self.settings_pages.active_field = None;
            cx.notify();
            return false;
        }
        let multiline = field.multiline();
        let max_chars = field.max_chars();
        let Some(target) = self.settings_field_mut(&field) else {
            return false;
        };
        if key.key == "backspace" {
            target.pop();
        } else if key.key == "enter" {
            if multiline && target.chars().count() < max_chars {
                target.push('\n');
            } else {
                self.settings_pages.active_field = None;
            }
        } else if key.modifiers.secondary() && key.key == "a" {
            target.clear();
        } else if key.modifiers.secondary() && key.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                let remaining = max_chars.saturating_sub(target.chars().count());
                target.extend(
                    text.chars()
                        .filter(|c| !c.is_control() || (multiline && *c == '\n'))
                        .take(remaining),
                );
            }
        } else if !key.modifiers.control && !key.modifiers.platform && !key.modifiers.alt {
            if let Some(text) = &key.key_char {
                let remaining = max_chars.saturating_sub(target.chars().count());
                target.extend(
                    text.chars()
                        .filter(|c| !c.is_control() || (multiline && *c == '\n'))
                        .take(remaining),
                );
            }
        } else {
            return false;
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    fn settings_field_mut(&mut self, field: &SettingsField) -> Option<&mut String> {
        match field {
            SettingsField::Signature(account_id) => Some(
                self.settings_pages
                    .signature_drafts
                    .entry(account_id.clone())
                    .or_default(),
            ),
            SettingsField::TemplateName => self
                .settings_pages
                .editing_template
                .as_mut()
                .map(|t| &mut t.name),
            SettingsField::TemplateSubject => self
                .settings_pages
                .editing_template
                .as_mut()
                .map(|t| &mut t.subject),
            SettingsField::TemplateBody => self
                .settings_pages
                .editing_template
                .as_mut()
                .map(|t| &mut t.body),
            SettingsField::SavedViewRename => self
                .settings_pages
                .renaming_view
                .as_mut()
                .map(|v| &mut v.name),
            SettingsField::RuleSender => Some(&mut self.settings_pages.rule_draft.sender),
            SettingsField::RuleInstruction => Some(&mut self.settings_pages.rule_draft.instruction),
            SettingsField::AgentName => Some(&mut self.settings_pages.new_agent_name),
            SettingsField::GoogleClientId => Some(&mut self.settings_pages.google_client_id),
            SettingsField::GoogleClientSecret => {
                Some(&mut self.settings_pages.google_client_secret)
            }
            SettingsField::JevApiKey => Some(&mut self.settings_pages.jev_api_key),
        }
    }

    fn settings_text_box(
        &self,
        id: impl Into<ElementId>,
        field: SettingsField,
        value: &str,
        placeholder: &'static str,
        masked: bool,
        multiline: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = theme::palette();
        let active = self.settings_pages.active_field.as_ref() == Some(&field);
        let privacy_hidden = self.settings.privacy && !active && !masked && !value.is_empty();
        let shown = if masked {
            mask_secret(value)
        } else if privacy_hidden {
            "Hidden in privacy mode".to_owned()
        } else {
            value.to_owned()
        };
        let empty = value.is_empty();
        let text = if empty {
            if active {
                "|".to_owned()
            } else {
                placeholder.to_owned()
            }
        } else if active {
            format!("{shown}|")
        } else {
            shown
        };
        keep_pointer_focus(div().id(id.into()))
            .w_full()
            .when(multiline, |box_| box_.min_h(px(76.)).items_start().py_2())
            .when(!multiline, |box_| box_.h(px(34.)).items_center())
            .px_3()
            .flex()
            .rounded(px(theme::CONTROL_RADIUS))
            .border_1()
            .border_color(rgb(if active {
                palette.accent
            } else {
                palette.control_border
            }))
            .bg(rgb(palette.pane))
            .text_size(px(theme::LABEL_SIZE))
            .text_color(rgb(if empty && !active {
                palette.muted
            } else {
                palette.ink
            }))
            .cursor_text()
            .tab_index(0)
            .focus(theme::focus_ring)
            .on_click(cx.listener(move |inbox, _, _, cx| {
                inbox.settings_pages.active_field = Some(field.clone());
                cx.notify();
            }))
            .child(div().w_full().min_w_0().child(text))
    }

    fn csrf(&self) -> Option<String> {
        self.snapshot.as_ref().map(|s| s.csrf.clone())
    }

    fn save_compose_preferences(
        &mut self,
        next: ComposePreferences,
        kind: ComposeSaveKind,
        success_note: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.settings_pages.busy {
            return;
        }
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.save_compose_preferences(&csrf, &next) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(saved) => {
                        if let Some(snapshot) = &mut inbox.snapshot {
                            snapshot.compose_preferences = saved.clone();
                        }
                        match kind {
                            ComposeSaveKind::Signature(account_id) => {
                                let sig = saved
                                    .signatures
                                    .get(&account_id)
                                    .cloned()
                                    .unwrap_or_default();
                                inbox
                                    .settings_pages
                                    .signature_drafts
                                    .insert(account_id, sig);
                            }
                            ComposeSaveKind::Template => {
                                inbox.settings_pages.editing_template = None;
                            }
                            ComposeSaveKind::DeleteTemplate(deleted_id) => {
                                if inbox
                                    .settings_pages
                                    .editing_template
                                    .as_ref()
                                    .and_then(|t| t.id.as_deref())
                                    == Some(deleted_id.as_str())
                                {
                                    inbox.settings_pages.editing_template = None;
                                }
                            }
                            ComposeSaveKind::UndoDelay => {}
                        }
                        inbox.settings_pages.status = Some(success_note.to_owned());
                    }
                    Err(err) => {
                        inbox.settings_pages.error = Some(err.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_inbox_autopilot(&mut self, next: InboxAutopilot, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.save_inbox_autopilot(&csrf, &next) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(saved) => {
                        if let Some(snapshot) = &mut inbox.snapshot {
                            snapshot.inbox_autopilot = saved;
                        }
                        inbox.settings_pages.status =
                            Some("Inbox Autopilot settings saved.".to_owned());
                    }
                    Err(err) => {
                        inbox.settings_pages.error = Some(err.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn fetch_saved_views(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.saved_views_loading {
            return;
        }
        self.settings_pages.saved_views_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.saved_views() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.saved_views_loading = false;
                match result {
                    Ok(views) => inbox.settings_pages.saved_views = Some(views),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn commit_saved_view_rename(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let Some(rename) = self.settings_pages.renaming_view.clone() else {
            return;
        };
        let trimmed = rename.name.trim().to_owned();
        if trimmed.is_empty() {
            self.settings_pages.error = Some("Enter a name for the saved view.".to_owned());
            cx.notify();
            return;
        }
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.rename_saved_view(&csrf, &rename.id, rename.revision, &trimmed)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(_) => {
                        inbox.settings_pages.renaming_view = None;
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status = Some("Saved view renamed.".to_owned());
                        inbox.fetch_saved_views(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_saved_view(&mut self, id: String, revision: u64, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_saved_view(&csrf, &id, revision) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.status = Some("Saved view deleted.".to_owned());
                        inbox.fetch_saved_views(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_new_rule(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let accounts = self.rail_accounts();
        let account_id = self
            .settings_pages
            .rule_draft
            .account_id
            .clone()
            .filter(|id| accounts.iter().any(|a| &a.id == id))
            .or_else(|| self.account_filter.clone())
            .or_else(|| (accounts.len() == 1).then(|| accounts[0].id.clone()));
        let Some(account_id) = account_id else {
            self.settings_pages.error = Some(if accounts.is_empty() {
                "Connect an account before creating a sorting rule.".to_owned()
            } else {
                "Choose which account this sorting rule applies to.".to_owned()
            });
            cx.notify();
            return;
        };
        let draft = self.settings_pages.rule_draft.clone();
        let sender = draft.sender.trim().to_owned();
        let instruction = draft.instruction.trim().to_owned();
        if sender.is_empty() || instruction.is_empty() {
            self.settings_pages.error =
                Some("Enter both a sender email address and an instruction.".to_owned());
            cx.notify();
            return;
        }
        let category = if draft.important {
            "important"
        } else {
            "other"
        };
        let tab = if draft.important {
            Some("primary")
        } else {
            Some(draft.tab)
        };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.save_rule(
                &csrf,
                &account_id,
                &sender,
                &instruction,
                category,
                tab,
                draft.relevance,
                draft.apply_existing,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.rule_draft = RuleDraft::default();
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status = Some("Sorting rule saved.".to_owned());
                        inbox.refresh(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_rule(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let delete_id = id.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_rule(&csrf, &delete_id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        if let Some(snapshot) = &mut inbox.snapshot {
                            snapshot.rules.retain(|rule| rule.id != id);
                        }
                        inbox.settings_pages.status = Some("Sorting rule deleted.".to_owned());
                        inbox.refresh(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn sync_sender_logos(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.sync_logos(&csrf) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(summary) => {
                        inbox.settings_pages.status = Some(format!(
                            "Checked {} domains: {} found, {} missing{}.",
                            summary.total,
                            summary.found,
                            summary.missing,
                            if summary.failed > 0 {
                                format!(", {} failed", summary.failed)
                            } else {
                                String::new()
                            }
                        ));
                        inbox.settings_pages.logo_sync = Some(summary);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn fetch_mcp_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.mcp_loading {
            return;
        }
        self.settings_pages.mcp_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.mcp_settings() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.mcp_loading = false;
                match result {
                    Ok(mcp) => inbox.settings_pages.mcp = Some(mcp),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn update_mcp_settings(
        &mut self,
        enabled: Option<bool>,
        allow_sending: Option<bool>,
        regenerate_token: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.update_mcp_settings(&csrf, enabled, allow_sending, regenerate_token)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(mut mcp) => {
                        if mcp.endpoint.is_none() {
                            mcp.endpoint = inbox
                                .settings_pages
                                .mcp
                                .as_ref()
                                .and_then(|old| old.endpoint.clone());
                        }
                        inbox.settings_pages.mcp = Some(mcp);
                        inbox.settings_pages.status = Some(if regenerate_token {
                            "MCP token regenerated.".to_owned()
                        } else {
                            "MCP settings updated.".to_owned()
                        });
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn fetch_agent_grants(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.grants_loading {
            return;
        }
        self.settings_pages.grants_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.agent_grants() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.grants_loading = false;
                match result {
                    Ok(grants) => inbox.settings_pages.grants = Some(grants),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn create_agent_grant(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let name = self.settings_pages.new_agent_name.trim().to_owned();
        if name.is_empty() {
            self.settings_pages.error = Some("Enter a name for the assistant.".to_owned());
            cx.notify();
            return;
        }
        let accounts = self.rail_accounts();
        let account_ids: Vec<String> = if accounts.len() == 1 {
            vec![accounts[0].id.clone()]
        } else {
            accounts
                .iter()
                .filter(|account| self.settings_pages.new_agent_accounts.contains(&account.id))
                .map(|account| account.id.clone())
                .collect()
        };
        if account_ids.is_empty() {
            self.settings_pages.error =
                Some("Select at least one account to share with this assistant.".to_owned());
            cx.notify();
            return;
        }
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.create_agent_grant(&csrf, &name, &account_ids) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(_) => {
                        inbox.settings_pages.new_agent_name.clear();
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status = Some("Assistant access created.".to_owned());
                        inbox.fetch_agent_grants(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete_agent_grant(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.delete_agent_grant(&csrf, &id) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.status = Some("Assistant removed.".to_owned());
                        inbox.fetch_agent_grants(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_google_config(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let client_id = self.settings_pages.google_client_id.trim().to_owned();
        let client_secret = self.settings_pages.google_client_secret.trim().to_owned();
        if client_id.is_empty() && client_secret.is_empty() {
            self.settings_pages.error =
                Some("Enter a Google Client ID or Client Secret to save.".to_owned());
            cx.notify();
            return;
        }
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.save_config(
                &csrf,
                (!client_id.is_empty()).then_some(client_id.as_str()),
                (!client_secret.is_empty()).then_some(client_secret.as_str()),
                None,
                None,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.google_client_secret.clear();
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status =
                            Some("Google sign-in settings saved.".to_owned());
                        inbox.refresh(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_jev_config(&mut self, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        let provider = self.settings_pages.jev_provider.clone();
        let api_key = self.settings_pages.jev_api_key.trim().to_owned();
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx.background_executor().spawn(async move {
            api.save_config(
                &csrf,
                None,
                None,
                Some(provider.as_str()),
                (!api_key.is_empty()).then_some(api_key.as_str()),
            )
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(()) => {
                        inbox.settings_pages.jev_api_key.clear();
                        inbox.settings_pages.active_field = None;
                        inbox.settings_pages.status =
                            Some("Sorting provider settings saved.".to_owned());
                        inbox.refresh(cx);
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn fetch_phone_access(&mut self, cx: &mut Context<Self>) {
        if self.settings_pages.phone_loading {
            return;
        }
        self.settings_pages.phone_loading = true;
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.phone_access() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.phone_loading = false;
                match result {
                    Ok(status) => inbox.settings_pages.phone_access = Some(status),
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_phone_access(&mut self, enable: bool, cx: &mut Context<Self>) {
        let Some(csrf) = self.csrf() else { return };
        self.settings_pages.busy = true;
        self.settings_pages.error = None;
        self.settings_pages.status = None;
        cx.notify();
        let api = self.api.clone();
        let work = cx
            .background_executor()
            .spawn(async move { api.set_phone_access(&csrf, enable) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |inbox, cx| {
                inbox.settings_pages.busy = false;
                match result {
                    Ok(status) => {
                        inbox.settings_pages.phone_access = Some(status);
                        inbox.settings_pages.status = Some(if enable {
                            "Phone access enabled.".to_owned()
                        } else {
                            "Phone access disabled.".to_owned()
                        });
                    }
                    Err(err) => inbox.settings_pages.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn settings_feedback_banner(&self) -> Option<Div> {
        let palette = theme::palette();
        if let Some(error) = &self.settings_pages.error {
            Some(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(theme::CONTROL_RADIUS))
                    .border_1()
                    .border_color(rgb(palette.danger))
                    .bg(rgb(palette.raised))
                    .text_size(px(theme::PREVIEW_SIZE))
                    .text_color(rgb(palette.danger))
                    .child(error.clone()),
            )
        } else if let Some(status) = &self.settings_pages.status {
            Some(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(theme::CONTROL_RADIUS))
                    .border_1()
                    .border_color(rgb(palette.rule))
                    .bg(rgb(palette.selected))
                    .text_size(px(theme::PREVIEW_SIZE))
                    .text_color(rgb(palette.ink))
                    .child(status.clone()),
            )
        } else {
            None
        }
    }

    pub(crate) fn templates_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let prefs = self
            .snapshot
            .as_ref()
            .map(|s| s.compose_preferences.clone())
            .unwrap_or_default();
        let undo_secs = prefs.undo_send_seconds.unwrap_or(0);
        let accounts = self.rail_accounts();
        let busy = self.settings_pages.busy;

        let undo_card = settings_card(vec![setting_row(
            "Undo send delay",
            Some("Wait briefly before delivering outgoing email so you can cancel.".into()),
            div()
                .flex()
                .p(px(3.))
                .gap_0p5()
                .rounded(px(theme::CONTROL_RADIUS))
                .bg(rgb(palette.selected))
                .children(
                    [(0u64, "Off"), (5, "5s"), (10, "10s"), (30, "30s")]
                        .into_iter()
                        .map(|(secs, label)| {
                            let id = match secs {
                                0 => "undo-send-0",
                                5 => "undo-send-5",
                                10 => "undo-send-10",
                                _ => "undo-send-30",
                            };
                            segment(id, label, undo_secs == secs).on_click(cx.listener(
                                move |inbox, _, _, cx| {
                                    if inbox.settings_pages.busy {
                                        return;
                                    }
                                    let mut next = inbox
                                        .snapshot
                                        .as_ref()
                                        .map(|s| s.compose_preferences.clone())
                                        .unwrap_or_default();
                                    next.undo_send_seconds = Some(secs);
                                    inbox.save_compose_preferences(
                                        next,
                                        ComposeSaveKind::UndoDelay,
                                        "Undo send delay saved.",
                                        cx,
                                    );
                                },
                            ))
                        }),
                ),
        )]);

        let signature_rows: Vec<AnyElement> = if accounts.is_empty() {
            vec![setting_row(
                "No connected accounts",
                Some("Add an email account first to configure a signature.".into()),
                div(),
            )]
        } else {
            accounts
                .iter()
                .enumerate()
                .map(|(index, account)| {
                    let account_id = account.id.clone();
                    let draft_value = self
                        .settings_pages
                        .signature_drafts
                        .get(&account_id)
                        .cloned()
                        .or_else(|| prefs.signatures.get(&account_id).cloned())
                        .unwrap_or_default();
                    let save_id = account_id.clone();
                    let label = self.account_label(index, account);
                    div()
                        .w_full()
                        .px_4()
                        .py_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(theme::LABEL_SIZE))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(palette.ink))
                                        .child(label),
                                )
                                .child(
                                    action_button(
                                        SharedString::from(format!("save-sig-{index}")),
                                        "Save signature",
                                        false,
                                        !busy,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            if inbox.settings_pages.busy {
                                                return;
                                            }
                                            let mut next = inbox
                                                .snapshot
                                                .as_ref()
                                                .map(|s| s.compose_preferences.clone())
                                                .unwrap_or_default();
                                            let text = inbox
                                                .settings_pages
                                                .signature_drafts
                                                .get(&save_id)
                                                .cloned()
                                                .unwrap_or_default();
                                            if text.trim().is_empty() {
                                                next.signatures.remove(&save_id);
                                            } else {
                                                next.signatures.insert(save_id.clone(), text);
                                            }
                                            inbox.save_compose_preferences(
                                                next,
                                                ComposeSaveKind::Signature(save_id.clone()),
                                                "Signature saved.",
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        )
                        .child(self.settings_text_box(
                            SharedString::from(format!("sig-input-{index}")),
                            SettingsField::Signature(account_id),
                            &draft_value,
                            "Add a sign-off appended to new messages…",
                            false,
                            true,
                            cx,
                        ))
                        .into_any_element()
                })
                .collect()
        };

        let mut template_rows: Vec<AnyElement> = vec![setting_row(
            "Message templates",
            Some("Insert reusable replies and follow-ups when composing.".into()),
            action_button("settings-new-template", "New template", false, !busy).on_click(
                cx.listener(|inbox, _, _, cx| {
                    inbox.settings_pages.editing_template = Some(TemplateDraft {
                        id: None,
                        name: String::new(),
                        subject: String::new(),
                        body: String::new(),
                    });
                    inbox.settings_pages.active_field = Some(SettingsField::TemplateName);
                    cx.notify();
                }),
            ),
        )];

        if let Some(draft) = &self.settings_pages.editing_template {
            template_rows.push(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .bg(rgb(palette.soft))
                    .child(self.settings_text_box(
                        "template-name-input",
                        SettingsField::TemplateName,
                        &draft.name,
                        "Template name (required)",
                        false,
                        false,
                        cx,
                    ))
                    .child(self.settings_text_box(
                        "template-subject-input",
                        SettingsField::TemplateSubject,
                        &draft.subject,
                        "Default subject (optional)",
                        false,
                        false,
                        cx,
                    ))
                    .child(self.settings_text_box(
                        "template-body-input",
                        SettingsField::TemplateBody,
                        &draft.body,
                        "Template body…",
                        false,
                        true,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                action_button("template-save", "Save template", true, !busy)
                                    .on_click(cx.listener(|inbox, _, _, cx| {
                                        if inbox.settings_pages.busy {
                                            return;
                                        }
                                        let Some(draft) =
                                            inbox.settings_pages.editing_template.clone()
                                        else {
                                            return;
                                        };
                                        let name = draft.name.trim().to_owned();
                                        if name.is_empty() {
                                            inbox.settings_pages.error =
                                                Some("Enter a name for the template.".to_owned());
                                            cx.notify();
                                            return;
                                        }
                                        let mut next = inbox
                                            .snapshot
                                            .as_ref()
                                            .map(|s| s.compose_preferences.clone())
                                            .unwrap_or_default();
                                        let id = draft
                                            .id
                                            .unwrap_or_else(|| format!("tpl-{}", now_millis()));
                                        let item = MessageTemplate {
                                            id: id.clone(),
                                            name,
                                            subject: draft.subject.replace(['\r', '\n'], " "),
                                            body: draft.body,
                                        };
                                        if let Some(existing) =
                                            next.templates.iter_mut().find(|t| t.id == id)
                                        {
                                            *existing = item;
                                        } else {
                                            next.templates.push(item);
                                        }
                                        inbox.save_compose_preferences(
                                            next,
                                            ComposeSaveKind::Template,
                                            "Template saved.",
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                action_button("template-cancel", "Cancel", false, !busy).on_click(
                                    cx.listener(|inbox, _, _, cx| {
                                        inbox.settings_pages.editing_template = None;
                                        inbox.settings_pages.active_field = None;
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if prefs.templates.is_empty() && self.settings_pages.editing_template.is_none() {
            template_rows.push(setting_row(
                "No templates yet",
                Some("Create a template to reuse text across messages.".into()),
                div(),
            ));
        } else {
            for (index, tpl) in prefs.templates.iter().enumerate() {
                let edit_tpl = tpl.clone();
                let del_id = tpl.id.clone();
                let (title, detail) = if self.settings.privacy {
                    (format!("Template {}", index + 1), None)
                } else {
                    let preview = if !tpl.subject.is_empty() {
                        tpl.subject.clone()
                    } else {
                        tpl.body.lines().next().unwrap_or_default().to_owned()
                    };
                    (
                        tpl.name.clone(),
                        (!preview.is_empty()).then(|| SharedString::from(preview)),
                    )
                };
                template_rows.push(setting_row(
                    title,
                    detail,
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            action_button(
                                SharedString::from(format!("edit-tpl-{index}")),
                                "Edit",
                                false,
                                !busy,
                            )
                            .on_click(cx.listener(
                                move |inbox, _, _, cx| {
                                    inbox.settings_pages.editing_template = Some(TemplateDraft {
                                        id: Some(edit_tpl.id.clone()),
                                        name: edit_tpl.name.clone(),
                                        subject: edit_tpl.subject.clone(),
                                        body: edit_tpl.body.clone(),
                                    });
                                    inbox.settings_pages.active_field =
                                        Some(SettingsField::TemplateName);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            action_button(
                                SharedString::from(format!("del-tpl-{index}")),
                                "Delete",
                                false,
                                !busy,
                            )
                            .on_click(cx.listener(
                                move |inbox, _, _, cx| {
                                    if inbox.settings_pages.busy {
                                        return;
                                    }
                                    let mut next = inbox
                                        .snapshot
                                        .as_ref()
                                        .map(|s| s.compose_preferences.clone())
                                        .unwrap_or_default();
                                    next.templates.retain(|t| t.id != del_id);
                                    inbox.save_compose_preferences(
                                        next,
                                        ComposeSaveKind::DeleteTemplate(del_id.clone()),
                                        "Template deleted.",
                                        cx,
                                    );
                                },
                            )),
                        ),
                ));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(undo_card)
            .child(section_heading("Signatures"))
            .child(settings_card(signature_rows))
            .child(section_heading("Templates"))
            .child(settings_card(template_rows))
    }

    pub(crate) fn inbox_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let autopilot = self
            .snapshot
            .as_ref()
            .map(|s| s.inbox_autopilot.clone())
            .unwrap_or_default();
        let busy = self.settings_pages.busy;

        let toggle_next = {
            let mut next = autopilot.clone();
            next.enabled = !autopilot.enabled;
            if next.enabled && next.tabs.is_empty() {
                next.tabs = vec!["promotions".to_owned(), "newsletters".to_owned()];
            }
            next
        };

        let autopilot_card =
            settings_card(vec![
                setting_row(
                    "Inbox Autopilot",
                    Some(
                        "Automatically archive low-value categories once they have been sorted."
                            .into(),
                    ),
                    switch("settings-autopilot", autopilot.enabled).on_click(cx.listener(
                        move |inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.save_inbox_autopilot(toggle_next.clone(), cx);
                            }
                        },
                    )),
                ),
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(theme::PREVIEW_SIZE))
                            .text_color(rgb(palette.muted))
                            .child("Categories handled by Autopilot"),
                    )
                    .child(div().flex().flex_wrap().gap_2().children(
                        AUTOPILOT_TABS.into_iter().map(|(id, label)| {
                            let selected = autopilot.tabs.iter().any(|t| t == id);
                            let mut next = autopilot.clone();
                            if selected {
                                next.tabs.retain(|t| t != id);
                                if next.tabs.is_empty() {
                                    next.enabled = false;
                                }
                            } else {
                                next.tabs.push(id.to_owned());
                            }
                            toggle_chip(
                                SharedString::from(format!("autopilot-tab-{id}")),
                                label,
                                selected,
                            )
                            .on_click(cx.listener(
                                move |inbox, _, _, cx| {
                                    if !inbox.settings_pages.busy {
                                        inbox.save_inbox_autopilot(next.clone(), cx);
                                    }
                                },
                            ))
                        }),
                    ))
                    .into_any_element(),
            ]);

        let view_rows: Vec<AnyElement> = match &self.settings_pages.saved_views {
            None if self.settings_pages.saved_views_loading => {
                vec![setting_row("Loading saved views…", None, div())]
            }
            None => vec![setting_row(
                "No saved views yet",
                Some("Save a filtered search from the command bar to pin it here.".into()),
                div(),
            )],
            Some(views) if views.is_empty() => vec![setting_row(
                "No saved views yet",
                Some("Save a filtered search from the command bar to pin it here.".into()),
                div(),
            )],
            Some(views) => views
                .iter()
                .enumerate()
                .map(|(index, view)| {
                    let is_renaming = self
                        .settings_pages
                        .renaming_view
                        .as_ref()
                        .is_some_and(|r| r.id == view.id);
                    if is_renaming {
                        let name = self
                            .settings_pages
                            .renaming_view
                            .as_ref()
                            .map(|r| r.name.clone())
                            .unwrap_or_default();
                        div()
                            .w_full()
                            .px_4()
                            .py_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(self.settings_text_box(
                                "rename-view-input",
                                SettingsField::SavedViewRename,
                                &name,
                                "Saved view name",
                                false,
                                false,
                                cx,
                            )))
                            .child(
                                action_button("rename-view-save", "Save", true, !busy).on_click(
                                    cx.listener(|inbox, _, _, cx| {
                                        inbox.commit_saved_view_rename(cx);
                                    }),
                                ),
                            )
                            .child(
                                action_button("rename-view-cancel", "Cancel", false, !busy)
                                    .on_click(cx.listener(|inbox, _, _, cx| {
                                        inbox.settings_pages.renaming_view = None;
                                        inbox.settings_pages.active_field = None;
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                    } else {
                        let view_for_rename = view.clone();
                        let del_id = view.id.clone();
                        let del_rev = view.revision;
                        setting_row(
                            view.name.clone(),
                            None,
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    action_button(
                                        SharedString::from(format!("rename-view-{index}")),
                                        "Rename",
                                        false,
                                        !busy,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            inbox.settings_pages.renaming_view =
                                                Some(SavedViewRename {
                                                    id: view_for_rename.id.clone(),
                                                    revision: view_for_rename.revision,
                                                    name: view_for_rename.name.clone(),
                                                });
                                            inbox.settings_pages.active_field =
                                                Some(SettingsField::SavedViewRename);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    action_button(
                                        SharedString::from(format!("delete-view-{index}")),
                                        "Delete",
                                        false,
                                        !busy,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            if !inbox.settings_pages.busy {
                                                inbox.delete_saved_view(
                                                    del_id.clone(),
                                                    del_rev,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                                ),
                        )
                    }
                })
                .collect(),
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(autopilot_card)
            .child(section_heading("Saved views"))
            .child(settings_card(view_rows))
    }

    pub(crate) fn sorting_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let rules = self
            .snapshot
            .as_ref()
            .map_or(&[][..], |s| s.rules.as_slice());
        let busy = self.settings_pages.busy;
        let draft = &self.settings_pages.rule_draft;

        let rule_rows: Vec<AnyElement> = if rules.is_empty() {
            vec![setting_row(
                "No sorting rules yet",
                Some("Add a sender rule below to teach Emc² how to classify future mail.".into()),
                div(),
            )]
        } else {
            rules
                .iter()
                .enumerate()
                .map(|(index, rule)| {
                    let del_id = rule.id.clone();
                    let target = rule
                        .tab
                        .as_deref()
                        .unwrap_or(if rule.category == "important" {
                            "primary"
                        } else {
                            "other"
                        });
                    let (title, detail) = if self.settings.privacy {
                        (
                            format!("Sender rule {}", index + 1),
                            format!("{target} · P{}", rule.relevance),
                        )
                    } else {
                        (
                            rule.sender.clone(),
                            format!("{} · {} · P{}", rule.instruction, target, rule.relevance),
                        )
                    };
                    setting_row(
                        title,
                        Some(SharedString::from(detail)),
                        action_button(
                            SharedString::from(format!("delete-rule-{index}")),
                            "Delete",
                            false,
                            !busy,
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.delete_rule(del_id.clone(), cx);
                            }
                        })),
                    )
                })
                .collect()
        };

        let accounts = self.rail_accounts();
        let selected_rule_account = self
            .settings_pages
            .rule_draft
            .account_id
            .clone()
            .or_else(|| self.account_filter.clone())
            .or_else(|| (accounts.len() == 1).then(|| accounts[0].id.clone()));
        let add_card = settings_card(vec![
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_3()
                .when(accounts.len() > 1, |form| {
                    form.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(theme::PREVIEW_SIZE))
                                    .text_color(rgb(palette.muted))
                                    .child("Account"),
                            )
                            .child(div().flex().flex_wrap().gap_1p5().children(
                                accounts.iter().enumerate().map(|(index, account)| {
                                    let account_id = account.id.clone();
                                    let active = selected_rule_account.as_deref()
                                        == Some(account.id.as_str());
                                    let label = self.account_label(index, account);
                                    toggle_chip(
                                        SharedString::from(format!("rule-account-{index}")),
                                        label,
                                        active,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            inbox.settings_pages.rule_draft.account_id =
                                                Some(account_id.clone());
                                            cx.notify();
                                        },
                                    ))
                                }),
                            )),
                    )
                })
                .child(self.settings_text_box(
                    "rule-sender-input",
                    SettingsField::RuleSender,
                    &draft.sender,
                    "Sender email (e.g. billing@example.com)",
                    false,
                    false,
                    cx,
                ))
                .child(self.settings_text_box(
                    "rule-instruction-input",
                    SettingsField::RuleInstruction,
                    &draft.instruction,
                    "Reason or sorting instruction",
                    false,
                    false,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .p(px(3.))
                                .gap_0p5()
                                .rounded(px(theme::CONTROL_RADIUS))
                                .bg(rgb(palette.selected))
                                .child(
                                    segment("rule-cat-important", "Important", draft.important)
                                        .on_click(cx.listener(|inbox, _, _, cx| {
                                            inbox.settings_pages.rule_draft.important = true;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    segment("rule-cat-other", "Other", !draft.important).on_click(
                                        cx.listener(|inbox, _, _, cx| {
                                            inbox.settings_pages.rule_draft.important = false;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .p(px(3.))
                                .gap_0p5()
                                .rounded(px(theme::CONTROL_RADIUS))
                                .bg(rgb(palette.selected))
                                .children(
                                    [(1u8, "Low"), (2, "Medium"), (3, "High")].into_iter().map(
                                        |(level, label)| {
                                            let id = match level {
                                                1 => "rule-rel-1",
                                                2 => "rule-rel-2",
                                                _ => "rule-rel-3",
                                            };
                                            segment(id, label, draft.relevance == level).on_click(
                                                cx.listener(move |inbox, _, _, cx| {
                                                    inbox.settings_pages.rule_draft.relevance =
                                                        level;
                                                    cx.notify();
                                                }),
                                            )
                                        },
                                    ),
                                ),
                        ),
                )
                .when(!draft.important, |form| {
                    form.child(div().flex().flex_wrap().gap_2().children(
                        RULE_OTHER_TABS.into_iter().map(|(id, label)| {
                            toggle_chip(
                                SharedString::from(format!("rule-tab-{id}")),
                                label,
                                draft.tab == id,
                            )
                            .on_click(cx.listener(
                                move |inbox, _, _, cx| {
                                    inbox.settings_pages.rule_draft.tab = id;
                                    cx.notify();
                                },
                            ))
                        }),
                    ))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    switch("rule-apply-existing", draft.apply_existing).on_click(
                                        cx.listener(|inbox, _, _, cx| {
                                            inbox.settings_pages.rule_draft.apply_existing ^= true;
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    div()
                                        .text_size(px(theme::PREVIEW_SIZE))
                                        .text_color(rgb(palette.muted))
                                        .child("Apply to matching existing mail"),
                                ),
                        )
                        .child(
                            action_button("rule-save-btn", "Save rule", true, !busy).on_click(
                                cx.listener(|inbox, _, _, cx| {
                                    if !inbox.settings_pages.busy {
                                        inbox.save_new_rule(cx);
                                    }
                                }),
                            ),
                        ),
                )
                .into_any_element(),
        ]);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(settings_card(rule_rows))
            .child(section_heading("Add sender rule"))
            .child(add_card)
    }

    pub(crate) fn branding_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.settings_pages.busy;
        let detail = if let Some(summary) = &self.settings_pages.logo_sync {
            format!(
                "Last sync checked {} domains ({} logos cached, {} missing).",
                summary.total, summary.found, summary.missing
            )
        } else {
            "Fetch and cache company logos for sender domains in your inbox.".to_owned()
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(settings_card(vec![setting_row(
                "Sender logo cache",
                Some(SharedString::from(detail)),
                action_button(
                    "settings-sync-logos",
                    if busy { "Syncing…" } else { "Sync logos" },
                    false,
                    !busy,
                )
                .on_click(cx.listener(|inbox, _, _, cx| {
                    if !inbox.settings_pages.busy {
                        inbox.sync_sender_logos(cx);
                    }
                })),
            )]))
    }

    pub(crate) fn notifications_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let prefs = self.sidebar.notifications;
        div().flex().flex_col().gap_3().child(settings_card(vec![
            setting_row(
                "Desktop notifications",
                Some(
                    "Preferences are saved locally; native GPUI alert delivery is not wired up yet."
                        .into(),
                ),
                switch("settings-notif-enabled", prefs.enabled).on_click(cx.listener(
                    |inbox, _, _, cx| {
                        inbox.sidebar.notifications.enabled ^= true;
                        inbox.save_sidebar();
                        cx.notify();
                    },
                )),
            ),
            setting_row(
                "Alert scope",
                Some("Choose which incoming messages trigger notifications.".into()),
                div()
                    .flex()
                    .p(px(3.))
                    .gap_0p5()
                    .rounded(px(theme::CONTROL_RADIUS))
                    .bg(rgb(palette.selected))
                    .child(
                        segment(
                            "notif-scope-important",
                            "Important",
                            prefs.scope == NotificationScope::Important,
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.sidebar.notifications.scope = NotificationScope::Important;
                            inbox.save_sidebar();
                            cx.notify();
                        })),
                    )
                    .child(
                        segment(
                            "notif-scope-all",
                            "All mail",
                            prefs.scope == NotificationScope::All,
                        )
                        .on_click(cx.listener(|inbox, _, _, cx| {
                            inbox.sidebar.notifications.scope = NotificationScope::All;
                            inbox.save_sidebar();
                            cx.notify();
                        })),
                    ),
            ),
            setting_row(
                "Show sender and subject",
                Some("Turn off to hide message details on lock screens and banners.".into()),
                switch("settings-notif-preview", prefs.show_preview).on_click(cx.listener(
                    |inbox, _, _, cx| {
                        inbox.sidebar.notifications.show_preview ^= true;
                        inbox.save_sidebar();
                        cx.notify();
                    },
                )),
            ),
        ]))
    }

    pub(crate) fn agents_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.settings_pages.busy;
        let mcp = self.settings_pages.mcp.clone().unwrap_or_default();
        let mcp_enabled = mcp.enabled;
        let mcp_send = mcp.allow_sending;
        let endpoint = mcp
            .endpoint
            .clone()
            .unwrap_or_else(|| "Localhost MCP endpoint".to_owned());
        let token = mcp.token.clone();

        let mut mcp_rows = vec![
            setting_row(
                "Local MCP server",
                Some("Allow local AI tools to read and organize mail over loopback HTTP.".into()),
                switch("settings-mcp-enabled", mcp_enabled).on_click(cx.listener(
                    move |inbox, _, _, cx| {
                        if !inbox.settings_pages.busy {
                            inbox.update_mcp_settings(Some(!mcp_enabled), None, false, cx);
                        }
                    },
                )),
            ),
            setting_row(
                "Allow sending via MCP",
                Some("Keep off so assistants can only prepare drafts for your review.".into()),
                switch("settings-mcp-send", mcp_send).on_click(cx.listener(
                    move |inbox, _, _, cx| {
                        if !inbox.settings_pages.busy {
                            inbox.update_mcp_settings(None, Some(!mcp_send), false, cx);
                        }
                    },
                )),
            ),
            setting_row(
                "MCP endpoint",
                Some(SharedString::from(endpoint.clone())),
                action_button("mcp-copy-endpoint", "Copy", false, mcp.endpoint.is_some()).on_click(
                    cx.listener(move |inbox, _, _, cx| {
                        if let Some(ep) = inbox
                            .settings_pages
                            .mcp
                            .as_ref()
                            .and_then(|m| m.endpoint.clone())
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(ep));
                            inbox.settings_pages.status =
                                Some("MCP endpoint copied to clipboard.".to_owned());
                            cx.notify();
                        }
                    }),
                ),
            ),
        ];

        let token_detail = match &token {
            Some(tok) if !tok.is_empty() => format!("{}…", tok.chars().take(8).collect::<String>()),
            _ => "Not generated yet".to_owned(),
        };
        mcp_rows.push(setting_row(
            "MCP bearer token",
            Some(SharedString::from(token_detail)),
            div()
                .flex()
                .items_center()
                .gap_2()
                .when_some(token.filter(|t| !t.is_empty()), |row, tok| {
                    row.child(
                        action_button("mcp-copy-token", "Copy", false, true).on_click(cx.listener(
                            move |inbox, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(tok.clone()));
                                inbox.settings_pages.status =
                                    Some("MCP token copied to clipboard.".to_owned());
                                cx.notify();
                            },
                        )),
                    )
                })
                .child(
                    action_button("mcp-regen-token", "Regenerate", false, !busy).on_click(
                        cx.listener(|inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.update_mcp_settings(None, None, true, cx);
                            }
                        }),
                    ),
                ),
        ));

        let mut grant_rows: Vec<AnyElement> = match &self.settings_pages.grants {
            None if self.settings_pages.grants_loading => {
                vec![setting_row("Loading assistants…", None, div())]
            }
            None => vec![setting_row(
                "No assistant grants yet",
                Some("Create a scoped assistant token below.".into()),
                div(),
            )],
            Some(grants) if grants.is_empty() => vec![setting_row(
                "No assistant grants yet",
                Some("Create a scoped assistant token below.".into()),
                div(),
            )],
            Some(grants) => grants
                .iter()
                .enumerate()
                .map(|(index, grant)| {
                    let del_id = grant.id.clone();
                    let grant_token = grant.token.clone();
                    let detail = format!(
                        "{} account{} · {} tool{}",
                        grant.account_ids.len(),
                        if grant.account_ids.len() == 1 {
                            ""
                        } else {
                            "s"
                        },
                        grant.tools.len(),
                        if grant.tools.len() == 1 { "" } else { "s" },
                    );
                    setting_row(
                        grant.name.clone(),
                        Some(SharedString::from(detail)),
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(grant_token.filter(|t| !t.is_empty()), |row, tok| {
                                row.child(
                                    action_button(
                                        SharedString::from(format!("grant-copy-{index}")),
                                        "Copy token",
                                        false,
                                        true,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                tok.clone(),
                                            ));
                                            inbox.settings_pages.status = Some(
                                                "Assistant token copied to clipboard.".to_owned(),
                                            );
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .child(
                                action_button(
                                    SharedString::from(format!("grant-del-{index}")),
                                    "Remove",
                                    false,
                                    !busy,
                                )
                                .on_click(cx.listener(
                                    move |inbox, _, _, cx| {
                                        if !inbox.settings_pages.busy {
                                            inbox.delete_agent_grant(del_id.clone(), cx);
                                        }
                                    },
                                )),
                            ),
                    )
                })
                .collect(),
        };

        let accounts = self.rail_accounts();
        grant_rows.push(
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2p5()
                .when(accounts.len() > 1, |box_| {
                    box_.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(px(theme::PREVIEW_SIZE))
                                    .text_color(rgb(theme::palette().muted))
                                    .child("Accounts this assistant can read"),
                            )
                            .child(div().flex().flex_wrap().gap_1p5().children(
                                accounts.iter().enumerate().map(|(index, account)| {
                                    let account_id = account.id.clone();
                                    let active = self
                                        .settings_pages
                                        .new_agent_accounts
                                        .contains(&account.id);
                                    let label = self.account_label(index, account);
                                    toggle_chip(
                                        SharedString::from(format!("agent-account-{index}")),
                                        label,
                                        active,
                                    )
                                    .on_click(cx.listener(
                                        move |inbox, _, _, cx| {
                                            if !inbox
                                                .settings_pages
                                                .new_agent_accounts
                                                .remove(&account_id)
                                            {
                                                inbox
                                                    .settings_pages
                                                    .new_agent_accounts
                                                    .insert(account_id.clone());
                                            }
                                            cx.notify();
                                        },
                                    ))
                                }),
                            )),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(self.settings_text_box(
                            "new-agent-name-input",
                            SettingsField::AgentName,
                            &self.settings_pages.new_agent_name,
                            "New assistant name…",
                            false,
                            false,
                            cx,
                        )))
                        .child(
                            action_button("create-agent-btn", "Add assistant", true, !busy)
                                .on_click(cx.listener(|inbox, _, _, cx| {
                                    if !inbox.settings_pages.busy {
                                        inbox.create_agent_grant(cx);
                                    }
                                })),
                        ),
                )
                .into_any_element(),
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_heading("Local MCP"))
            .child(settings_card(mcp_rows))
            .child(section_heading("Assistant access"))
            .child(settings_card(grant_rows))
    }

    pub(crate) fn connections_section(&self, cx: &mut Context<Self>) -> Div {
        let palette = theme::palette();
        let busy = self.settings_pages.busy;
        let google_configured = self.snapshot.as_ref().is_some_and(|s| s.google_configured);
        let jev_configured = self.snapshot.as_ref().is_some_and(|s| s.jev_configured);

        let google_card = settings_card(vec![
            setting_row(
                "Google OAuth",
                Some("Desktop credentials used when connecting Gmail accounts.".into()),
                pill(
                    if google_configured {
                        "Configured"
                    } else {
                        "Not configured"
                    },
                    google_configured,
                ),
            ),
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.settings_text_box(
                    "google-client-id-input",
                    SettingsField::GoogleClientId,
                    &self.settings_pages.google_client_id,
                    "Google Client ID",
                    false,
                    false,
                    cx,
                ))
                .child(self.settings_text_box(
                    "google-client-secret-input",
                    SettingsField::GoogleClientSecret,
                    &self.settings_pages.google_client_secret,
                    if google_configured {
                        "Saved — enter a new Client Secret to replace"
                    } else {
                        "Google Client Secret"
                    },
                    true,
                    false,
                    cx,
                ))
                .child(div().flex().justify_end().child(
                    action_button("save-google-btn", "Save Google", true, !busy).on_click(
                        cx.listener(|inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.save_google_config(cx);
                            }
                        }),
                    ),
                ))
                .into_any_element(),
        ]);

        let jev_card = settings_card(vec![
            setting_row(
                "Sorting provider (Jev)",
                Some("Optional AI decision model for classifying incoming mail.".into()),
                pill(
                    if jev_configured {
                        "Configured"
                    } else {
                        "Not configured"
                    },
                    jev_configured,
                ),
            ),
            setting_row(
                "Provider",
                None,
                div()
                    .flex()
                    .p(px(3.))
                    .gap_0p5()
                    .rounded(px(theme::CONTROL_RADIUS))
                    .bg(rgb(palette.selected))
                    .children(JEV_PROVIDERS.into_iter().map(|(id, label)| {
                        segment(
                            match id {
                                "vercel" => "jev-prov-vercel",
                                "openrouter" => "jev-prov-openrouter",
                                _ => "jev-prov-typesafe",
                            },
                            label,
                            self.settings_pages.jev_provider == id,
                        )
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            inbox.settings_pages.jev_provider = id.to_owned();
                            cx.notify();
                        }))
                    })),
            ),
            div()
                .w_full()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.settings_text_box(
                    "jev-api-key-input",
                    SettingsField::JevApiKey,
                    &self.settings_pages.jev_api_key,
                    if jev_configured {
                        "Saved — enter a new API key to replace"
                    } else {
                        "Provider API key"
                    },
                    true,
                    false,
                    cx,
                ))
                .child(div().flex().justify_end().child(
                    action_button("save-jev-btn", "Save provider", true, !busy).on_click(
                        cx.listener(|inbox, _, _, cx| {
                            if !inbox.settings_pages.busy {
                                inbox.save_jev_config(cx);
                            }
                        }),
                    ),
                ))
                .into_any_element(),
        ]);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(google_card)
            .child(section_heading("Sorting model"))
            .child(jev_card)
    }

    pub(crate) fn phone_access_section(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.settings_pages.busy;
        let rows: Vec<AnyElement> = match &self.settings_pages.phone_access {
            None if self.settings_pages.phone_loading => {
                vec![setting_row("Checking phone access…", None, div())]
            }
            None => vec![setting_row(
                "Phone access",
                Some("Could not read phone access status from the mail service.".into()),
                action_button("phone-retry", "Retry", false, !busy).on_click(cx.listener(
                    |inbox, _, _, cx| {
                        inbox.fetch_phone_access(cx);
                    },
                )),
            )],
            Some(status) => {
                let enabled = status.state == "enabled";
                let label = match status.state.as_str() {
                    "enabled" => "Enabled",
                    "disabled" => "Disabled",
                    _ => "Unavailable",
                };
                let detail = status.message.clone().unwrap_or_else(|| {
                    "Phone access is available when running the browser host over Tailscale HTTPS."
                        .to_owned()
                });
                let mut items = vec![setting_row(
                    "Tailscale HTTPS access",
                    Some(SharedString::from(detail)),
                    if status.can_manage {
                        switch("settings-phone-toggle", enabled)
                            .on_click(cx.listener(move |inbox, _, _, cx| {
                                if !inbox.settings_pages.busy {
                                    inbox.set_phone_access(!enabled, cx);
                                }
                            }))
                            .into_any_element()
                    } else {
                        pill(label, enabled).into_any_element()
                    },
                )];
                if let Some(url) = status.url.clone().filter(|u| !u.is_empty()) {
                    items.push(setting_row(
                        "Phone URL",
                        Some(SharedString::from(url.clone())),
                        action_button("phone-copy-url", "Copy", false, true).on_click(cx.listener(
                            move |inbox, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                inbox.settings_pages.status =
                                    Some("Phone access URL copied to clipboard.".to_owned());
                                cx.notify();
                            },
                        )),
                    ));
                }
                items
            }
        };
        div().flex().flex_col().gap_3().child(settings_card(rows))
    }
}
