//! The sidebar's saved shape: whether it is shown and which headings are folded.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Heading {
    Workspace,
    Mail,
    Accounts,
}

impl Heading {
    pub const ALL: [Self; 3] = [Self::Workspace, Self::Mail, Self::Accounts];

    fn id(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Mail => "mail",
            Self::Accounts => "accounts",
        }
    }
}

/// Where in-app notices appear inside the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoticePosition {
    BottomRight,
    BottomCenter,
    TopRight,
}

impl NoticePosition {
    pub const ALL: [Self; 3] = [Self::BottomRight, Self::BottomCenter, Self::TopRight];

    pub fn id(self) -> &'static str {
        match self {
            Self::BottomRight => "bottom-right",
            Self::BottomCenter => "bottom-center",
            Self::TopRight => "top-right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::BottomRight => "Bottom right",
            Self::BottomCenter => "Bottom center",
            Self::TopRight => "Top right",
        }
    }
}

/// How long an in-app notice stays visible.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoticeDuration {
    Short,
    Medium,
    Long,
    UntilDismissed,
}

impl NoticeDuration {
    pub const ALL: [Self; 4] = [Self::Short, Self::Medium, Self::Long, Self::UntilDismissed];

    /// Milliseconds, with 0 meaning the notice stays until dismissed.
    pub fn millis(self) -> u32 {
        match self {
            Self::Short => 3000,
            Self::Medium => 6000,
            Self::Long => 10000,
            Self::UntilDismissed => 0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Short => "3 seconds",
            Self::Medium => "6 seconds",
            Self::Long => "10 seconds",
            Self::UntilDismissed => "Until dismissed",
        }
    }
}

/// Sound played for new mail.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NotificationSound {
    System,
    Off,
    Custom,
}

impl NotificationSound {
    pub const ALL: [Self; 3] = [Self::System, Self::Off, Self::Custom];

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Off => "off",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System default",
            Self::Off => "Off",
            Self::Custom => "Custom audio",
        }
    }
}

/// Where the window keeps this layout, next to the profile's other preferences.
pub fn sidebar_file(preference: &std::path::Path) -> std::path::PathBuf {
    preference.with_file_name("gpui-sidebar")
}

/// Local delivery and appearance preferences, applied after each account's policy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NotificationPrefs {
    pub new_mail: bool,
    pub confirmations: bool,
    pub position: NoticePosition,
    pub duration: NoticeDuration,
    pub desktop: bool,
    pub sender: bool,
    pub subject: bool,
    pub preview: bool,
    pub open_mail: bool,
    pub sound: NotificationSound,
}

impl Default for NotificationPrefs {
    fn default() -> Self {
        Self {
            new_mail: true,
            confirmations: true,
            position: NoticePosition::BottomRight,
            duration: NoticeDuration::Medium,
            desktop: true,
            sender: false,
            subject: false,
            preview: false,
            open_mail: true,
            sound: NotificationSound::System,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}

impl AppearanceMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn resolve_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DesignSystem {
    #[default]
    Minimal,
    Skeuomorphic,
    Glass,
    Brutalist,
    Soft,
}

impl DesignSystem {
    pub const ALL: [Self; 5] = [
        Self::Minimal,
        Self::Skeuomorphic,
        Self::Glass,
        Self::Brutalist,
        Self::Soft,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Skeuomorphic => "skeuomorphic",
            Self::Glass => "glass",
            Self::Brutalist => "brutalist",
            Self::Soft => "soft",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Minimal => "Minimal",
            Self::Skeuomorphic => "Skeuomorphic",
            Self::Glass => "Glass",
            Self::Brutalist => "Brutalist",
            Self::Soft => "Soft",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Minimal => "Crisp flat surfaces and hairline rules",
            Self::Skeuomorphic => "Tactile bevels, highlights, and depth",
            Self::Glass => "Translucent sheen and luminous edges",
            Self::Brutalist => "Sharp corners, bold borders, hard shadows",
            Self::Soft => "Plush rounded cards and gentle elevation",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "minimal" | "default" | "flat" => Some(Self::Minimal),
            "skeuomorphic" | "skeuo" => Some(Self::Skeuomorphic),
            "glass" | "glassmorphism" => Some(Self::Glass),
            "brutalist" | "neobrutalist" => Some(Self::Brutalist),
            "soft" | "neumorphic" => Some(Self::Soft),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Minimal => 0,
            Self::Skeuomorphic => 1,
            Self::Glass => 2,
            Self::Brutalist => 3,
            Self::Soft => 4,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Skeuomorphic,
            2 => Self::Glass,
            3 => Self::Brutalist,
            4 => Self::Soft,
            _ => Self::Minimal,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ThemePreset {
    Lumen,
    #[default]
    Graphite,
    Midnight,
    Forest,
}

impl ThemePreset {
    pub const ALL: [Self; 4] = [Self::Lumen, Self::Graphite, Self::Midnight, Self::Forest];

    pub fn id(self) -> &'static str {
        match self {
            Self::Lumen => "lumen",
            Self::Graphite => "graphite",
            Self::Midnight => "midnight",
            Self::Forest => "forest",
        }
    }

    pub fn label(self, dark: bool) -> &'static str {
        match self {
            Self::Lumen => {
                if dark {
                    "Mass"
                } else {
                    "Lumen"
                }
            }
            Self::Graphite => "Graphite",
            Self::Midnight => "Midnight",
            Self::Forest => "Forest",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "lumen" | "mass" | "black" => Some(Self::Lumen),
            "graphite" => Some(Self::Graphite),
            "midnight" => Some(Self::Midnight),
            "forest" => Some(Self::Forest),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Lumen => 0,
            Self::Graphite => 1,
            Self::Midnight => 2,
            Self::Forest => 3,
        }
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AccentColor {
    Energy,
    #[default]
    Blue,
    Purple,
    Pink,
    Orange,
    Green,
    Graphite,
}

impl AccentColor {
    pub const ALL: [Self; 7] = [
        Self::Energy,
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::Orange,
        Self::Green,
        Self::Graphite,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Energy => "energy",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::Orange => "orange",
            Self::Green => "green",
            Self::Graphite => "graphite",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Energy => "Energy",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
            Self::Pink => "Pink",
            Self::Orange => "Orange",
            Self::Green => "Green",
            Self::Graphite => "Graphite",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "energy" => Some(Self::Energy),
            "blue" => Some(Self::Blue),
            "purple" => Some(Self::Purple),
            "pink" => Some(Self::Pink),
            "orange" => Some(Self::Orange),
            "green" => Some(Self::Green),
            "graphite" => Some(Self::Graphite),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Energy => 0,
            Self::Blue => 1,
            Self::Purple => 2,
            Self::Pink => 3,
            Self::Orange => 4,
            Self::Green => 5,
            Self::Graphite => 6,
        }
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WindowTransparency {
    #[default]
    Off,
    Subtle,
    Glass,
}

impl WindowTransparency {
    pub const ALL: [Self; 3] = [Self::Off, Self::Subtle, Self::Glass];
    pub const MACOS: [Self; 2] = [Self::Off, Self::Glass];

    pub fn choices(is_macos: bool) -> &'static [Self] {
        if is_macos { &Self::MACOS } else { &Self::ALL }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Subtle => "subtle",
            Self::Glass => "glass",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Subtle => "Subtle",
            Self::Glass => "Glass",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" | "none" => Some(Self::Off),
            "subtle" | "mica" => Some(Self::Subtle),
            "glass" | "acrylic" => Some(Self::Glass),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Subtle => 1,
            Self::Glass => 2,
        }
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ReadingPane {
    #[default]
    SideBySide,
    FullWidth,
}

impl ReadingPane {
    pub const ALL: [Self; 2] = [Self::SideBySide, Self::FullWidth];

    pub fn id(self) -> &'static str {
        match self {
            Self::SideBySide => "split",
            Self::FullWidth => "full",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SideBySide => "Side by side",
            Self::FullWidth => "Full width",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "split" | "side_by_side" => Some(Self::SideBySide),
            "full" | "full_width" => Some(Self::FullWidth),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ReaderToolbarMode {
    #[default]
    Compact,
    ActionsOnly,
    TwoRows,
}

impl ReaderToolbarMode {
    pub const ALL: [Self; 3] = [Self::Compact, Self::ActionsOnly, Self::TwoRows];

    pub fn id(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::ActionsOnly => "actions",
            Self::TwoRows => "separate",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "One compact row",
            Self::ActionsOnly => "Actions only",
            Self::TwoRows => "Two rows",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "compact" => Some(Self::Compact),
            "actions" => Some(Self::ActionsOnly),
            "separate" | "two_rows" => Some(Self::TwoRows),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ViewportEdges {
    #[default]
    Inset,
    Flush,
}

impl ViewportEdges {
    pub const ALL: [Self; 2] = [Self::Inset, Self::Flush];

    pub fn id(self) -> &'static str {
        match self {
            Self::Inset => "inset",
            Self::Flush => "flush",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Inset => "Inset",
            Self::Flush => "Flush",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "inset" => Some(Self::Inset),
            "flush" => Some(Self::Flush),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Density {
    pub const ALL: [Self; 2] = [Self::Comfortable, Self::Compact];

    pub fn id(self) -> &'static str {
        match self {
            Self::Comfortable => "comfortable",
            Self::Compact => "compact",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Comfortable => "Comfortable",
            Self::Compact => "Compact",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "comfortable" => Some(Self::Comfortable),
            "compact" => Some(Self::Compact),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WindowControlsStyle {
    MacOs,
    #[default]
    Windows,
}

impl WindowControlsStyle {
    pub const ALL: [Self; 2] = [Self::MacOs, Self::Windows];

    pub fn id(self) -> &'static str {
        match self {
            Self::MacOs => "mac",
            Self::Windows => "windows",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Windows => "Windows",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "mac" | "macos" => Some(Self::MacOs),
            "windows" => Some(Self::Windows),
            _ => None,
        }
    }
}

pub const DEFAULT_WINDOW_OPACITY: u8 = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AppearancePrefs {
    pub mode: AppearanceMode,
    pub theme: ThemePreset,
    pub design_system: DesignSystem,
    pub accent: AccentColor,
    pub transparency: WindowTransparency,
    pub window_opacity: u8,
    pub reading_pane: ReadingPane,
    pub reader_toolbar: ReaderToolbarMode,
    pub viewport_edges: ViewportEdges,
    pub density: Density,
    pub animations: bool,
    pub window_controls: WindowControlsStyle,
    pub window_controls_right: bool,
}

impl Default for AppearancePrefs {
    fn default() -> Self {
        Self {
            mode: AppearanceMode::default(),
            theme: ThemePreset::default(),
            design_system: DesignSystem::default(),
            accent: AccentColor::default(),
            transparency: WindowTransparency::default(),
            window_opacity: DEFAULT_WINDOW_OPACITY,
            reading_pane: ReadingPane::default(),
            reader_toolbar: ReaderToolbarMode::default(),
            viewport_edges: ViewportEdges::default(),
            density: Density::default(),
            animations: true,
            window_controls: WindowControlsStyle::default(),
            window_controls_right: true,
        }
    }
}

impl NotificationPrefs {
    fn switches(&mut self) -> [(&'static str, &mut bool, bool); 7] {
        let defaults = Self::default();
        [
            ("in-app", &mut self.new_mail, defaults.new_mail),
            (
                "confirmations",
                &mut self.confirmations,
                defaults.confirmations,
            ),
            ("desktop", &mut self.desktop, defaults.desktop),
            ("sender", &mut self.sender, defaults.sender),
            ("subject", &mut self.subject, defaults.subject),
            ("preview", &mut self.preview, defaults.preview),
            ("open-mail", &mut self.open_mail, defaults.open_mail),
        ]
    }

    /// Applies one saved `notifications …` value, ignoring unknown keys and values.
    fn apply(&mut self, setting: &str) {
        let Some((key, value)) = setting.split_once(' ') else {
            // Earlier GPUI builds saved `notifications off` for the desktop switch.
            if setting == "off" {
                self.desktop = false;
            }
            return;
        };
        match key {
            "position" => {
                if let Some(position) = NoticePosition::ALL.into_iter().find(|p| p.id() == value) {
                    self.position = position;
                }
            }
            "duration" => {
                if let Some(duration) = NoticeDuration::ALL
                    .into_iter()
                    .find(|d| d.millis().to_string() == value)
                {
                    self.duration = duration;
                }
            }
            "sound" => {
                if let Some(sound) = NotificationSound::ALL.into_iter().find(|s| s.id() == value) {
                    self.sound = sound;
                }
            }
            _ => {
                let on = match value {
                    "on" => true,
                    "off" => false,
                    _ => return,
                };
                if let Some((_, target, _)) = self
                    .switches()
                    .into_iter()
                    .find(|(name, _, _)| *name == key)
                {
                    *target = on;
                }
            }
        }
    }

    fn lines(mut self) -> Vec<String> {
        let defaults = Self::default();
        let mut lines: Vec<String> = self
            .switches()
            .into_iter()
            .filter(|(_, value, default)| **value != *default)
            .map(|(name, value, _)| {
                format!("notifications {name} {}", if *value { "on" } else { "off" })
            })
            .collect();
        if self.position != defaults.position {
            lines.push(format!("notifications position {}", self.position.id()));
        }
        if self.duration != defaults.duration {
            lines.push(format!("notifications duration {}", self.duration.millis()));
        }
        if self.sound != defaults.sound {
            lines.push(format!("notifications sound {}", self.sound.id()));
        }
        lines
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum StartupView {
    Attention,
    Inbox,
    #[default]
    Today,
    Saved(String),
}

impl StartupView {
    pub fn id(&self) -> String {
        match self {
            Self::Attention => "attention".to_owned(),
            Self::Inbox => "inbox".to_owned(),
            Self::Today => "today".to_owned(),
            Self::Saved(id) => format!("saved {id}"),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        match trimmed {
            "attention" => Some(Self::Attention),
            "inbox" => Some(Self::Inbox),
            "today" => Some(Self::Today),
            _ => trimmed
                .strip_prefix("saved ")
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(|id| Self::Saved(id.to_owned())),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SidebarPin {
    Saved(String),
    AutoLabel(String),
}

impl SidebarPin {
    pub fn stable_id(&self) -> String {
        match self {
            Self::Saved(id) => format!("saved-{id}"),
            Self::AutoLabel(id) => format!("auto-label-{id}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinKind {
    SavedView,
    AutoLabel,
}

/// Privacy-safe numbered title shared by the sidebar and Settings.
pub fn pin_title(kind: PinKind, index: usize, name: &str, privacy: bool) -> String {
    if privacy {
        let label = match kind {
            PinKind::SavedView => "Saved view",
            PinKind::AutoLabel => "Auto Label",
        };
        format!("{label} {}", index + 1)
    } else {
        name.to_owned()
    }
}

/// Which reorder controls a pin row exposes, independent of pointer or keyboard input.
pub fn pin_edit_directions(index: usize, pin_count: usize) -> (bool, bool) {
    (index > 0, index + 1 < pin_count)
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct InboxPrefs {
    pub startup: StartupView,
    pub pinned_views: Vec<SidebarPin>,
    pub excluded_accounts: Vec<String>,
}

impl InboxPrefs {
    pub fn is_pin(&self, pin: &SidebarPin) -> bool {
        self.pinned_views.iter().any(|known| known == pin)
    }

    pub fn set_pin(&mut self, pin: SidebarPin, pinned: bool) {
        if !pinned {
            self.pinned_views.retain(|known| known != &pin);
        } else if !self.pinned_views.contains(&pin) {
            self.pinned_views.push(pin);
        }
    }

    pub fn swap_pins(&mut self, a: &SidebarPin, b: &SidebarPin) -> bool {
        let Some(i) = self.pinned_views.iter().position(|pin| pin == a) else {
            return false;
        };
        let Some(j) = self.pinned_views.iter().position(|pin| pin == b) else {
            return false;
        };
        if i == j {
            return false;
        }
        self.pinned_views.swap(i, j);
        true
    }

    /// Moves a visible pin past its visible neighbor, ignoring stale hidden pins.
    pub fn move_visible_pin(
        &mut self,
        pin: &SidebarPin,
        visible: &[SidebarPin],
        direction: isize,
    ) -> bool {
        let Some(position) = visible.iter().position(|known| known == pin) else {
            return false;
        };
        let Some(neighbor_position) = position.checked_add_signed(direction) else {
            return false;
        };
        let Some(neighbor) = visible.get(neighbor_position) else {
            return false;
        };
        self.swap_pins(pin, neighbor)
    }

    pub fn is_pinned(&self, view_id: &str) -> bool {
        self.is_pin(&SidebarPin::Saved(view_id.to_owned()))
    }

    pub fn set_pinned(&mut self, view_id: &str, pinned: bool) {
        self.set_pin(SidebarPin::Saved(view_id.to_owned()), pinned);
    }

    pub fn is_account_excluded(&self, account_id: &str) -> bool {
        self.excluded_accounts.iter().any(|id| id == account_id)
    }

    /// Whether a message account belongs in Inbox for the selected account scope.
    pub fn includes_inbox_account(&self, account_filter: Option<&str>, account_id: &str) -> bool {
        account_filter.map_or_else(|| !self.is_account_excluded(account_id), |id| id == account_id)
    }

    pub fn set_account_included(&mut self, account_id: &str, included: bool) {
        if included {
            self.excluded_accounts.retain(|id| id != account_id);
        } else if !self.is_account_excluded(account_id) {
            self.excluded_accounts.push(account_id.to_owned());
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SidebarLayout {
    pub open: bool,
    folded: [bool; 3],
    pub notifications: NotificationPrefs,
    pub appearance: AppearancePrefs,
    pub inbox: InboxPrefs,
}

impl Default for SidebarLayout {
    fn default() -> Self {
        Self {
            open: true,
            folded: [false; 3],
            notifications: NotificationPrefs::default(),
            appearance: AppearancePrefs::default(),
            inbox: InboxPrefs::default(),
        }
    }
}

impl SidebarLayout {
    /// Reads the saved layout; unknown lines are ignored so older files still load.
    pub fn parse(text: &str) -> Self {
        let mut layout = Self::default();
        for line in text.lines().map(str::trim) {
            if line == "closed" {
                layout.open = false;
            } else if let Some(id) = line.strip_prefix("folded ")
                && let Some(index) = Heading::ALL.iter().position(|heading| heading.id() == id)
            {
                layout.folded[index] = true;
            } else if let Some(setting) = line.strip_prefix("notifications ") {
                layout.notifications.apply(setting);
            } else if let Some(value) = line.strip_prefix("appearance mode ")
                && let Some(mode) = AppearanceMode::parse(value)
            {
                layout.appearance.mode = mode;
            } else if let Some(value) = line.strip_prefix("appearance theme ")
                && let Some(theme) = ThemePreset::parse(value)
            {
                layout.appearance.theme = theme;
            } else if let Some(value) = line.strip_prefix("appearance design_system ")
                && let Some(design_system) = DesignSystem::parse(value)
            {
                layout.appearance.design_system = design_system;
            } else if let Some(value) = line.strip_prefix("appearance accent ")
                && let Some(accent) = AccentColor::parse(value)
            {
                layout.appearance.accent = accent;
            } else if let Some(value) = line.strip_prefix("appearance transparency ")
                && let Some(transparency) = WindowTransparency::parse(value)
            {
                layout.appearance.transparency = transparency;
            } else if let Some(value) = line.strip_prefix("appearance opacity ")
                && let Ok(opacity) = value.parse::<u8>()
            {
                layout.appearance.window_opacity = opacity.min(100);
            } else if let Some(value) = line.strip_prefix("appearance reading ")
                && let Some(reading_pane) = ReadingPane::parse(value)
            {
                layout.appearance.reading_pane = reading_pane;
            } else if let Some(value) = line.strip_prefix("appearance reader_toolbar ")
                && let Some(reader_toolbar) = ReaderToolbarMode::parse(value)
            {
                layout.appearance.reader_toolbar = reader_toolbar;
            } else if let Some(value) = line.strip_prefix("appearance viewport_edges ")
                && let Some(viewport_edges) = ViewportEdges::parse(value)
            {
                layout.appearance.viewport_edges = viewport_edges;
            } else if let Some(value) = line.strip_prefix("appearance density ")
                && let Some(density) = Density::parse(value)
            {
                layout.appearance.density = density;
            } else if let Some(value) = line.strip_prefix("appearance animations ") {
                match value {
                    "on" => layout.appearance.animations = true,
                    "off" => layout.appearance.animations = false,
                    _ => {}
                }
            } else if let Some(value) = line.strip_prefix("appearance window_controls ")
                && let Some(style) = WindowControlsStyle::parse(value)
            {
                layout.appearance.window_controls = style;
            } else if let Some(value) = line.strip_prefix("appearance window_controls_side ") {
                match value {
                    "left" => layout.appearance.window_controls_right = false,
                    "right" => layout.appearance.window_controls_right = true,
                    _ => {}
                }
            } else if let Some(rest) = line.strip_prefix("inbox startup ")
                && let Some(startup) = StartupView::parse(rest)
            {
                layout.inbox.startup = startup;
            } else if let Some(id) = line.strip_prefix("inbox pinned-label ") {
                let id = id.trim();
                if !id.is_empty() {
                    layout
                        .inbox
                        .set_pin(SidebarPin::AutoLabel(id.to_owned()), true);
                }
            } else if let Some(id) = line.strip_prefix("inbox pinned ") {
                let id = id.trim();
                if !id.is_empty() {
                    layout.inbox.set_pin(SidebarPin::Saved(id.to_owned()), true);
                }
            } else if let Some(id) = line.strip_prefix("inbox excluded ") {
                let id = id.trim();
                if !id.is_empty() {
                    layout.inbox.set_account_included(id, false);
                }
            }
        }
        layout
    }

    pub fn serialize(&self) -> String {
        let mut lines = Vec::new();
        if !self.open {
            lines.push("closed".to_owned());
        }
        for heading in Heading::ALL {
            if self.folded(heading) {
                lines.push(format!("folded {}", heading.id()));
            }
        }
        lines.extend(self.notifications.lines());
        if self.appearance.mode != AppearanceMode::default() {
            lines.push(format!("appearance mode {}", self.appearance.mode.id()));
        }
        if self.appearance.theme != ThemePreset::default() {
            lines.push(format!("appearance theme {}", self.appearance.theme.id()));
        }
        if self.appearance.design_system != DesignSystem::default() {
            lines.push(format!(
                "appearance design_system {}",
                self.appearance.design_system.id()
            ));
        }
        if self.appearance.accent != AccentColor::default() {
            lines.push(format!("appearance accent {}", self.appearance.accent.id()));
        }
        if self.appearance.transparency != WindowTransparency::default() {
            lines.push(format!(
                "appearance transparency {}",
                self.appearance.transparency.id()
            ));
        }
        if self.appearance.window_opacity != DEFAULT_WINDOW_OPACITY {
            lines.push(format!(
                "appearance opacity {}",
                self.appearance.window_opacity.min(100)
            ));
        }
        if self.appearance.reading_pane != ReadingPane::default() {
            lines.push(format!(
                "appearance reading {}",
                self.appearance.reading_pane.id()
            ));
        }
        if self.appearance.reader_toolbar != ReaderToolbarMode::default() {
            lines.push(format!(
                "appearance reader_toolbar {}",
                self.appearance.reader_toolbar.id()
            ));
        }
        if self.appearance.viewport_edges != ViewportEdges::default() {
            lines.push(format!(
                "appearance viewport_edges {}",
                self.appearance.viewport_edges.id()
            ));
        }
        if self.appearance.density != Density::default() {
            lines.push(format!("appearance density {}", self.appearance.density.id()));
        }
        if !self.appearance.animations {
            lines.push("appearance animations off".to_owned());
        }
        if self.appearance.window_controls != WindowControlsStyle::default() {
            lines.push(format!(
                "appearance window_controls {}",
                self.appearance.window_controls.id()
            ));
        }
        if !self.appearance.window_controls_right {
            lines.push("appearance window_controls_side left".to_owned());
        }
        if self.inbox.startup != StartupView::Today {
            lines.push(format!("inbox startup {}", self.inbox.startup.id()));
        }
        for pin in &self.inbox.pinned_views {
            match pin {
                SidebarPin::Saved(id) => lines.push(format!("inbox pinned {id}")),
                SidebarPin::AutoLabel(id) => lines.push(format!("inbox pinned-label {id}")),
            }
        }
        for id in &self.inbox.excluded_accounts {
            lines.push(format!("inbox excluded {id}"));
        }
        lines.join("\n")
    }

    pub fn folded(&self, heading: Heading) -> bool {
        self.folded[heading as usize]
    }

    pub fn toggle_fold(&mut self, heading: Heading) {
        self.folded[heading as usize] ^= true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_layout_round_trips() {
        let mut layout = SidebarLayout::default();
        layout.open = false;
        layout.toggle_fold(Heading::Mail);
        layout.toggle_fold(Heading::Accounts);
        let text = layout.serialize();
        assert_eq!(text, "closed\nfolded mail\nfolded accounts");
        assert_eq!(SidebarLayout::parse(&text), layout);
    }

    #[test]
    fn unknown_or_empty_files_open_every_heading() {
        let layout = SidebarLayout::parse("folded later\nwide\n");
        assert!(layout.open);
        assert!(
            Heading::ALL
                .into_iter()
                .all(|heading| !layout.folded(heading))
        );
    }

    #[test]
    fn notification_preferences_round_trip() {
        let mut layout = SidebarLayout::default();
        layout.notifications = NotificationPrefs {
            new_mail: false,
            confirmations: false,
            position: NoticePosition::TopRight,
            duration: NoticeDuration::UntilDismissed,
            desktop: false,
            sender: true,
            subject: true,
            preview: true,
            open_mail: false,
            sound: NotificationSound::Custom,
        };
        let text = layout.serialize();
        assert_eq!(
            text,
            "notifications in-app off\nnotifications confirmations off\nnotifications desktop off\n\
             notifications sender on\nnotifications subject on\nnotifications preview on\n\
             notifications open-mail off\nnotifications position top-right\n\
             notifications duration 0\nnotifications sound custom"
        );
        assert_eq!(SidebarLayout::parse(&text), layout);
    }

    #[test]
    fn appearance_preferences_round_trip() {
        let mut layout = SidebarLayout::default();
        layout.appearance.mode = AppearanceMode::Dark;
        layout.appearance.theme = ThemePreset::Midnight;
        layout.appearance.accent = AccentColor::Energy;
        let text = layout.serialize();
        assert_eq!(
            text,
            "appearance mode dark\nappearance theme midnight\nappearance accent energy"
        );
        assert_eq!(SidebarLayout::parse(&text), layout);
    }

    #[test]
    fn appearance_parse_handles_legacy_theme_aliases_and_unknowns() {
        let layout = SidebarLayout::parse(
            "appearance mode light\nappearance theme black\nappearance accent green\nappearance mode bogus\nappearance theme unknown\nappearance accent neon",
        );
        assert_eq!(layout.appearance.mode, AppearanceMode::Light);
        assert_eq!(layout.appearance.theme, ThemePreset::Lumen);
        assert_eq!(layout.appearance.accent, AccentColor::Green);
    }

    #[test]
    fn appearance_mode_resolves_system_dark_preference() {
        assert!(!AppearanceMode::System.resolve_dark(false));
        assert!(AppearanceMode::System.resolve_dark(true));
        assert!(!AppearanceMode::Light.resolve_dark(true));
        assert!(AppearanceMode::Dark.resolve_dark(false));
    }

    #[test]
    fn appearance_window_layout_density_and_controls_round_trip() {
        let mut layout = SidebarLayout::default();
        layout.appearance.transparency = WindowTransparency::Glass;
        layout.appearance.window_opacity = 72;
        layout.appearance.reading_pane = ReadingPane::FullWidth;
        layout.appearance.reader_toolbar = ReaderToolbarMode::ActionsOnly;
        layout.appearance.viewport_edges = ViewportEdges::Flush;
        layout.appearance.density = Density::Compact;
        layout.appearance.animations = false;
        layout.appearance.window_controls = WindowControlsStyle::MacOs;
        layout.appearance.window_controls_right = false;
        let text = layout.serialize();
        assert_eq!(
            text,
            concat!(
                "appearance transparency glass\n",
                "appearance opacity 72\n",
                "appearance reading full\n",
                "appearance reader_toolbar actions\n",
                "appearance viewport_edges flush\n",
                "appearance density compact\n",
                "appearance animations off\n",
                "appearance window_controls mac\n",
                "appearance window_controls_side left"
            )
        );
        assert_eq!(SidebarLayout::parse(&text), layout);
    }

    #[test]
    fn appearance_parse_clamps_opacity_and_ignores_invalid_values() {
        let layout = SidebarLayout::parse(concat!(
            "appearance transparency mica\n",
            "appearance opacity 145\n",
            "appearance reading bogus\n",
            "appearance reader_toolbar separate\n",
            "appearance viewport_edges nope\n",
            "appearance density compact\n",
            "appearance animations maybe\n",
            "appearance window_controls unknown\n",
            "appearance window_controls_side center\n",
        ));
        assert_eq!(layout.appearance.transparency, WindowTransparency::Subtle);
        assert_eq!(layout.appearance.window_opacity, 100);
        assert_eq!(layout.appearance.reading_pane, ReadingPane::SideBySide);
        assert_eq!(layout.appearance.reader_toolbar, ReaderToolbarMode::TwoRows);
        assert_eq!(layout.appearance.viewport_edges, ViewportEdges::Inset);
        assert_eq!(layout.appearance.density, Density::Compact);
        assert!(layout.appearance.animations);
        assert_eq!(
            layout.appearance.window_controls,
            WindowControlsStyle::Windows
        );
        assert!(layout.appearance.window_controls_right);
    }

    #[test]
    fn transparency_choices_omit_subtle_on_macos() {
        assert_eq!(
            WindowTransparency::choices(true),
            &[WindowTransparency::Off, WindowTransparency::Glass]
        );
        assert_eq!(
            WindowTransparency::choices(false),
            &[
                WindowTransparency::Off,
                WindowTransparency::Subtle,
                WindowTransparency::Glass
            ]
        );
    }

    #[test]
    fn default_notification_preferences_write_nothing() {
        assert_eq!(SidebarLayout::default().serialize(), "");
        let mut layout = SidebarLayout::default();
        layout.notifications.duration = NoticeDuration::Short;
        layout.notifications.position = NoticePosition::BottomCenter;
        layout.notifications.sound = NotificationSound::Off;
        let text = layout.serialize();
        assert_eq!(
            text,
            "notifications position bottom-center\nnotifications duration 3000\nnotifications sound off"
        );
        assert_eq!(SidebarLayout::parse(&text), layout);
    }

    #[test]
    fn earlier_notification_lines_and_bad_values_are_tolerated() {
        let layout = SidebarLayout::parse(
            "notifications off\nnotifications scope all\nnotifications preview off\n\
             notifications duration 4500\nnotifications sound loud\nnotifications sender maybe",
        );
        let expected = NotificationPrefs {
            desktop: false,
            ..NotificationPrefs::default()
        };
        assert_eq!(layout.notifications, expected);
    }

    #[test]
    fn inbox_preferences_round_trip() {
        let mut layout = SidebarLayout::default();
        layout.inbox.startup = StartupView::Saved("view-1".to_owned());
        layout.inbox.set_pinned("view-1", true);
        layout.inbox.set_pinned("view-2", true);
        layout.inbox.set_pinned("view-1", true);
        layout.inbox.set_account_included("acc-1", false);
        layout.inbox.set_account_included("acc-1", false);
        let text = layout.serialize();
        assert_eq!(
            text,
            "inbox startup saved view-1\ninbox pinned view-1\ninbox pinned view-2\ninbox excluded acc-1"
        );
        assert_eq!(SidebarLayout::parse(&text), layout);

        layout.inbox.set_pinned("view-1", false);
        layout.inbox.set_account_included("acc-1", true);
        layout.inbox.startup = StartupView::Attention;
        assert_eq!(SidebarLayout::parse(&layout.serialize()), layout);

        layout.inbox.startup = StartupView::Today;
        assert_eq!(SidebarLayout::parse(&layout.serialize()), layout);
    }

    #[test]
    fn mixed_pin_preferences_round_trip_in_order() {
        let text = "inbox pinned a
inbox pinned-label label
inbox pinned b";
        let layout = SidebarLayout::parse(text);
        assert_eq!(
            layout.inbox.pinned_views,
            vec![
                SidebarPin::Saved("a".into()),
                SidebarPin::AutoLabel("label".into()),
                SidebarPin::Saved("b".into()),
            ]
        );
        assert_eq!(layout.serialize(), text);
        assert_eq!(SidebarLayout::parse(&layout.serialize()), layout);
    }

    #[test]
    fn mixed_pins_dedup_only_within_type_and_unpin_boundaries() {
        let mut prefs = InboxPrefs::default();
        prefs.set_pin(SidebarPin::Saved("same".into()), true);
        prefs.set_pin(SidebarPin::AutoLabel("same".into()), true);
        prefs.set_pin(SidebarPin::Saved("same".into()), true);
        prefs.set_pin(SidebarPin::AutoLabel("same".into()), true);
        assert_eq!(
            prefs.pinned_views,
            vec![
                SidebarPin::Saved("same".into()),
                SidebarPin::AutoLabel("same".into())
            ]
        );
        prefs.set_pin(SidebarPin::Saved("same".into()), false);
        assert_eq!(
            prefs.pinned_views,
            vec![SidebarPin::AutoLabel("same".into())]
        );
        prefs.set_pin(SidebarPin::AutoLabel("same".into()), false);
        assert!(prefs.pinned_views.is_empty());
        assert!(!prefs.swap_pins(
            &SidebarPin::Saved("missing".into()),
            &SidebarPin::Saved("other".into())
        ));
    }

    #[test]
    fn visible_pin_moves_ignore_stale_hidden_neighbors() {
        let mut prefs = InboxPrefs::default();
        for pin in [
            SidebarPin::Saved("a".into()),
            SidebarPin::Saved("stale".into()),
            SidebarPin::AutoLabel("b".into()),
            SidebarPin::Saved("c".into()),
        ] {
            prefs.set_pin(pin, true);
        }
        let visible = vec![
            SidebarPin::Saved("a".into()),
            SidebarPin::AutoLabel("b".into()),
            SidebarPin::Saved("c".into()),
        ];
        assert!(!prefs.move_visible_pin(&visible[0], &visible, -1));
        assert!(prefs.move_visible_pin(&visible[0], &visible, 1));
        assert_eq!(
            prefs.pinned_views,
            vec![
                SidebarPin::AutoLabel("b".into()),
                SidebarPin::Saved("stale".into()),
                SidebarPin::Saved("a".into()),
                SidebarPin::Saved("c".into()),
            ]
        );
        assert!(!prefs.move_visible_pin(&visible[2], &visible, 1));
    }

    #[test]
    fn pin_titles_hide_names_with_stable_source_numbers() {
        assert_eq!(
            pin_title(PinKind::SavedView, 2, "Receipts", false),
            "Receipts"
        );
        assert_eq!(
            pin_title(PinKind::SavedView, 2, "Receipts", true),
            "Saved view 3"
        );
        assert_eq!(
            pin_title(PinKind::AutoLabel, 0, "VIP", true),
            "Auto Label 1"
        );
    }

    #[test]
    fn inbox_scope_honors_exclusions_only_for_all_accounts() {
        let mut prefs = InboxPrefs::default();
        prefs.set_account_included("acc-excluded", false);
        assert!(prefs.includes_inbox_account(None, "acc-included"));
        assert!(!prefs.includes_inbox_account(None, "acc-excluded"));
        assert!(prefs.includes_inbox_account(Some("acc-excluded"), "acc-excluded"));
        assert!(!prefs.includes_inbox_account(Some("acc-included"), "acc-excluded"));
    }

    #[test]
    fn pin_edit_directions_stop_at_row_boundaries() {
        assert_eq!(pin_edit_directions(0, 1), (false, false));
        assert_eq!(pin_edit_directions(0, 3), (false, true));
        assert_eq!(pin_edit_directions(1, 3), (true, true));
        assert_eq!(pin_edit_directions(2, 3), (true, false));
    }

    #[test]
    fn default_startup_view_is_today() {
        assert_eq!(StartupView::default(), StartupView::Today);
        assert_eq!(SidebarLayout::default().inbox.startup, StartupView::Today);
        assert_eq!(SidebarLayout::parse("").inbox.startup, StartupView::Today);
        assert_eq!(
            SidebarLayout::parse("inbox startup attention").inbox.startup,
            StartupView::Attention
        );
        assert_eq!(
            SidebarLayout::parse("inbox startup inbox").inbox.startup,
            StartupView::Inbox
        );
    }

    #[test]
    fn design_system_preferences_round_trip() {
        assert_eq!(DesignSystem::default(), DesignSystem::Minimal);
        assert_eq!(
            SidebarLayout::default().appearance.design_system,
            DesignSystem::Minimal
        );
        for system in DesignSystem::ALL {
            assert_eq!(DesignSystem::from_index(system.index()), system);
            assert_eq!(DesignSystem::parse(system.id()), Some(system));
            let mut layout = SidebarLayout::default();
            layout.appearance.design_system = system;
            let text = layout.serialize();
            if system == DesignSystem::Minimal {
                assert!(!text.contains("appearance design_system"));
            } else {
                assert!(text.contains(&format!("appearance design_system {}", system.id())));
            }
            assert_eq!(SidebarLayout::parse(&text), layout);
        }
        assert_eq!(DesignSystem::parse("skeuo"), Some(DesignSystem::Skeuomorphic));
        assert_eq!(DesignSystem::parse("glassmorphism"), Some(DesignSystem::Glass));
        assert_eq!(DesignSystem::parse("neobrutalist"), Some(DesignSystem::Brutalist));
        assert_eq!(DesignSystem::parse("neumorphic"), Some(DesignSystem::Soft));
        assert_eq!(DesignSystem::parse("unknown"), None);
    }
}
