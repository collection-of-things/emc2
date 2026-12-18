//! Update channel preference, GitHub release checks, and direct in-place self-updates for the GPUI desktop app.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    env, fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

pub const CANONICAL_REPO: &str = "collection-of-things/emc2";
const API_BASE: &str = "https://api.github.com/repos/collection-of-things/emc2";
const DOWNLOAD_ROOT: &str = "https://github.com/collection-of-things/emc2/releases/download/";
const TAG_URL_ROOT: &str = "https://github.com/collection-of-things/emc2/releases/tag/";
const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const NIGHTLY_PAGE_SIZE: usize = 20;
const NIGHTLY_MAX_PAGES: usize = 5;
const MAX_ASSETS: usize = 100;
const MAX_INSTALLER_SIZE: u64 = 1024 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;
#[cfg(any(target_os = "windows", test))]
const WINDOWS_UPDATE_FILES: [&str; 4] = [
    "Emc2.exe",
    "emc2-gpui-prototype.exe",
    "emc2-mail-service.exe",
    "icon.ico",
];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns the app version baked in from `package.json` at build time.
pub fn app_version() -> &'static str {
    option_env!("EMC2_APP_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateChannel {
    #[default]
    Stable,
    Nightly,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }

    pub fn parse(raw: &str) -> Self {
        if raw.trim() == "nightly" {
            Self::Nightly
        } else {
            Self::Stable
        }
    }

    pub fn is_nightly(self) -> bool {
        self == Self::Nightly
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Stable => Self::Nightly,
            Self::Nightly => Self::Stable,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    WindowsX64,
    MacosArm64,
    MacosX64,
    LinuxX64,
}

impl Platform {
    pub fn current() -> Option<Self> {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Some(Self::WindowsX64)
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Some(Self::MacosArm64)
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            Some(Self::MacosX64)
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            Some(Self::LinuxX64)
        }
        #[cfg(not(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
        )))]
        {
            None
        }
    }

    pub fn installer_name(self, version: &str) -> String {
        match self {
            Self::WindowsX64 => format!("Emc2-{version}-win-x64.exe"),
            Self::MacosArm64 => format!("Emc2-{version}-mac-arm64-gpui.dmg"),
            Self::MacosX64 => format!("Emc2-{version}-mac-x64-gpui.dmg"),
            Self::LinuxX64 => format!("Emc2-{version}-linux-x86_64.AppImage"),
        }
    }

    pub fn direct_asset_name(self, version: &str) -> String {
        match self {
            Self::WindowsX64 => format!("Emc2-{version}-win-x64.zip"),
            Self::MacosArm64 => format!("Emc2-{version}-mac-arm64-gpui.dmg"),
            Self::MacosX64 => format!("Emc2-{version}-mac-x64-gpui.dmg"),
            Self::LinuxX64 => format!("Emc2-{version}-linux-x86_64.AppImage"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectUpdatePayload {
    pub asset_name: String,
    pub download_url: String,
    pub size: u64,
    pub checksums_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: String,
    pub download_url: String,
    pub release_url: String,
    pub direct_payload: Option<DirectUpdatePayload>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateInstallStage {
    Downloading,
    Verifying,
    Applying,
    Restarting,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Current,
    Available(AvailableUpdate),
    Installing {
        version: String,
        stage: UpdateInstallStage,
    },
    InstallError {
        update: AvailableUpdate,
        message: String,
    },
    Error,
}

impl UpdateStatus {
    pub fn is_checking(&self) -> bool {
        matches!(self, Self::Checking)
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Installing { .. })
    }

    pub fn description(&self, channel: UpdateChannel) -> String {
        match self {
            Self::Idle => "Check for updates to see if this version is current.".to_owned(),
            Self::Checking => "Checking for updates…".to_owned(),
            Self::Current => match channel {
                UpdateChannel::Nightly => "No newer nightly is available.".to_owned(),
                UpdateChannel::Stable => "No newer stable version is available.".to_owned(),
            },
            Self::Available(update) => {
                if can_direct_update(update) {
                    format!("Update {} is ready to install.", update.version)
                } else {
                    format!("Update {} is available.", update.version)
                }
            }
            Self::Installing { version, stage } => match stage {
                UpdateInstallStage::Downloading => format!("Downloading update {version}…"),
                UpdateInstallStage::Verifying => format!("Verifying update {version}…"),
                UpdateInstallStage::Applying => format!("Installing update {version}…"),
                UpdateInstallStage::Restarting => format!("Restarting Emc² to finish updating to {version}…"),
            },
            Self::InstallError { update, message } => {
                format!("Could not install update {}: {message}", update.version)
            }
            Self::Error => "Could not confirm the latest version. Try checking again.".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    Current,
    Available(AvailableUpdate),
}

#[derive(Debug)]
pub enum UpdateError {
    UnsupportedPlatform,
    Network(String),
    Metadata(String),
    Candidate(String),
    Checksum(String),
    Install(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => {
                f.write_str("Update checks are unavailable on this platform.")
            }
            Self::Network(detail) => write!(f, "Network error while checking updates: {detail}"),
            Self::Metadata(detail) => write!(f, "Invalid update metadata: {detail}"),
            Self::Candidate(detail) => write!(f, "Invalid update candidate: {detail}"),
            Self::Checksum(detail) => write!(f, "Checksum verification failed: {detail}"),
            Self::Install(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for UpdateError {}

pub fn channel_file(preference: &Path) -> PathBuf {
    preference.with_file_name("update-channel")
}

/// Reads the persisted channel preference. Stable is always the default.
pub fn load_channel(preference: Option<&Path>) -> UpdateChannel {
    preference
        .and_then(|path| fs::read_to_string(channel_file(path)).ok())
        .map(|text| UpdateChannel::parse(&text))
        .unwrap_or(UpdateChannel::Stable)
}

/// Atomically persists the selected update channel beside the profile's preferences.
pub fn save_channel(preference: &Path, channel: UpdateChannel) -> io::Result<()> {
    let target = channel_file(preference);
    if let Some(directory) = target.parent() {
        fs::create_dir_all(directory)?;
    }
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staged = target.with_file_name(format!(
        "update-channel.{}.{}.tmp",
        std::process::id(),
        counter
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write_result = (|| -> io::Result<()> {
        let mut file = options.open(&staged)?;
        file.write_all(channel.as_str().as_bytes())?;
        file.flush()?;
        fs::rename(&staged, &target)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    write_result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionParts {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: bool,
}

fn parse_non_negative_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if part.len() > 1 && part.starts_with('0') {
        return None;
    }
    part.parse().ok()
}

fn valid_ident_part(part: &str, reject_leading_zero_numeric: bool) -> bool {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return false;
    }
    if reject_leading_zero_numeric
        && part.len() > 1
        && part.starts_with('0')
        && part.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    true
}

pub fn parse_version(version: &str, stable_only: bool) -> Option<VersionParts> {
    if version.is_empty() || version.len() > 100 {
        return None;
    }
    let (without_build, build) = match version.split_once('+') {
        Some((before, after)) => (before, Some(after)),
        None => (version, None),
    };
    let (core, prerelease) = match without_build.split_once('-') {
        Some((before, after)) => (before, Some(after)),
        None => (without_build, None),
    };
    if stable_only && (prerelease.is_some() || build.is_some()) {
        return None;
    }
    let mut nums = core.split('.');
    let major = parse_non_negative_part(nums.next()?)?;
    let minor = parse_non_negative_part(nums.next()?)?;
    let patch = parse_non_negative_part(nums.next()?)?;
    if nums.next().is_some() {
        return None;
    }
    if let Some(pre) = prerelease
        && !pre.split('.').all(|part| valid_ident_part(part, true))
    {
        return None;
    }
    if let Some(meta) = build
        && !meta.split('.').all(|part| valid_ident_part(part, false))
    {
        return None;
    }
    Some(VersionParts {
        major,
        minor,
        patch,
        prerelease: prerelease.is_some(),
    })
}

pub fn parse_nightly_version(version: &str) -> Option<(u64, u64, u64, u64, u64)> {
    let parsed = parse_version(version, false)?;
    if version.contains('+') {
        return None;
    }
    let (_, pre) = version.split_once('-')?;
    let mut parts = pre.split('.');
    if parts.next()? != "nightly" {
        return None;
    }
    let date_str = parts.next()?;
    let run_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if date_str.len() != 8
        || !date_str.starts_with(|c: char| ('1'..='9').contains(&c))
        || !date_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if run_str.is_empty()
        || !run_str.starts_with(|c: char| ('1'..='9').contains(&c))
        || !run_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let date = date_str.parse().ok()?;
    let run = run_str.parse().ok()?;
    Some((parsed.major, parsed.minor, parsed.patch, date, run))
}

pub fn is_higher_stable_version(candidate: &str, current: &str) -> bool {
    let (Some(next), Some(installed)) = (
        parse_version(candidate, true),
        parse_version(current, false),
    ) else {
        return false;
    };
    match (next.major, next.minor, next.patch).cmp(&(
        installed.major,
        installed.minor,
        installed.patch,
    )) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => installed.prerelease,
    }
}

pub fn is_higher_nightly_version(candidate: &str, current: &str) -> bool {
    let (Some(next), Some(installed)) = (
        parse_nightly_version(candidate),
        parse_version(current, false),
    ) else {
        return false;
    };
    match (next.0, next.1, next.2).cmp(&(installed.major, installed.minor, installed.patch)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => parse_nightly_version(current)
            .is_some_and(|nightly| (next.3, next.4) > (nightly.3, nightly.4)),
    }
}

pub fn update_release_version(
    tag: &str,
    prerelease: bool,
    channel: UpdateChannel,
) -> Option<String> {
    let version = tag.strip_prefix('v')?;
    let valid = match channel {
        UpdateChannel::Nightly => prerelease && parse_nightly_version(version).is_some(),
        UpdateChannel::Stable => !prerelease && parse_version(version, true).is_some(),
    };
    valid.then(|| version.to_owned())
}

#[derive(Deserialize)]
struct GitHubRelease {
    draft: bool,
    prerelease: bool,
    tag_name: String,
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

fn validate_release(
    release: &GitHubRelease,
    current_version: &str,
    platform: Platform,
    channel: UpdateChannel,
    download_root: &str,
    tag_url_root: &str,
) -> Result<UpdateCheck, UpdateError> {
    if release.draft || release.assets.len() > MAX_ASSETS {
        return Err(UpdateError::Candidate("Unexpected release payload.".into()));
    }
    let Some(version) = update_release_version(&release.tag_name, release.prerelease, channel)
    else {
        return Err(UpdateError::Candidate(
            "Release tag does not match channel.".into(),
        ));
    };
    if parse_version(current_version, false).is_none() {
        return Err(UpdateError::Candidate("Invalid installed version.".into()));
    }
    let higher = match channel {
        UpdateChannel::Nightly => is_higher_nightly_version(&version, current_version),
        UpdateChannel::Stable => is_higher_stable_version(&version, current_version),
    };
    if !higher {
        return Ok(UpdateCheck::Current);
    }

    let mut seen = HashSet::new();
    for asset in &release.assets {
        let expected_url = format!("{download_root}{}/{}", release.tag_name, asset.name);
        if asset.name.is_empty()
            || asset.name.len() > 200
            || !seen.insert(asset.name.as_str())
            || asset.size == 0
            || asset.browser_download_url != expected_url
        {
            return Err(UpdateError::Candidate(
                "Invalid release asset entry.".into(),
            ));
        }
    }

    let expected_name = platform.installer_name(&version);
    let Some(asset) = release
        .assets
        .iter()
        .find(|asset| asset.name == expected_name)
    else {
        return Err(UpdateError::Candidate(format!(
            "Missing installer asset {expected_name}."
        )));
    };
    if asset.size > MAX_INSTALLER_SIZE {
        return Err(UpdateError::Candidate(
            "Installer asset exceeds size limit.".into(),
        ));
    }
    let direct_name = platform.direct_asset_name(&version);
    let direct_payload = release
        .assets
        .iter()
        .find(|entry| entry.name == direct_name && entry.size <= MAX_INSTALLER_SIZE)
        .and_then(|direct_asset| {
            release
                .assets
                .iter()
                .find(|entry| {
                    entry.name == CHECKSUMS_ASSET_NAME && entry.size <= MAX_METADATA_BYTES
                })
                .map(|checksums| DirectUpdatePayload {
                    asset_name: direct_asset.name.clone(),
                    download_url: direct_asset.browser_download_url.clone(),
                    size: direct_asset.size,
                    checksums_url: checksums.browser_download_url.clone(),
                })
        });
    Ok(UpdateCheck::Available(AvailableUpdate {
        version,
        download_url: asset.browser_download_url.clone(),
        release_url: format!("{tag_url_root}{}", release.tag_name),
        direct_payload,
    }))
}

fn read_json_bounded(agent: &ureq::Agent, url: &str) -> Result<String, UpdateError> {
    let response = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", &format!("Emc2/{}", app_version()))
        .call()
        .map_err(|error| UpdateError::Network(error.to_string()))?;
    let mut body = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|error| UpdateError::Network(error.to_string()))?;
    if body.len() as u64 > MAX_METADATA_BYTES {
        return Err(UpdateError::Metadata(
            "Metadata response exceeded size limit.".into(),
        ));
    }
    String::from_utf8(body).map_err(|error| UpdateError::Metadata(error.to_string()))
}

pub fn check_updates(channel: UpdateChannel) -> Result<UpdateCheck, UpdateError> {
    let platform = Platform::current().ok_or(UpdateError::UnsupportedPlatform)?;
    check_updates_at(
        API_BASE,
        DOWNLOAD_ROOT,
        TAG_URL_ROOT,
        app_version(),
        platform,
        channel,
    )
}

pub fn check_updates_at(
    api_base: &str,
    download_root: &str,
    tag_url_root: &str,
    current_version: &str,
    platform: Platform,
    channel: UpdateChannel,
) -> Result<UpdateCheck, UpdateError> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(METADATA_TIMEOUT))
        .build()
        .new_agent();

    match channel {
        UpdateChannel::Stable => {
            let raw = read_json_bounded(&agent, &format!("{api_base}/releases/latest"))?;
            let release: GitHubRelease = serde_json::from_str(&raw)
                .map_err(|error| UpdateError::Metadata(error.to_string()))?;
            validate_release(
                &release,
                current_version,
                platform,
                channel,
                download_root,
                tag_url_root,
            )
        }
        UpdateChannel::Nightly => {
            for page in 1..=NIGHTLY_MAX_PAGES {
                let raw = read_json_bounded(
                    &agent,
                    &format!("{api_base}/releases?per_page={NIGHTLY_PAGE_SIZE}&page={page}"),
                )?;
                let releases: Vec<GitHubRelease> = serde_json::from_str(&raw)
                    .map_err(|error| UpdateError::Metadata(error.to_string()))?;
                if releases.len() > NIGHTLY_PAGE_SIZE {
                    return Err(UpdateError::Candidate("Too many releases in page.".into()));
                }
                let mut latest: Option<(String, GitHubRelease)> = None;
                let page_len = releases.len();
                for release in releases {
                    if release.draft {
                        continue;
                    }
                    let Some(version) = update_release_version(
                        &release.tag_name,
                        release.prerelease,
                        UpdateChannel::Nightly,
                    ) else {
                        continue;
                    };
                    let replace = match &latest {
                        None => true,
                        Some((best, _)) => is_higher_nightly_version(&version, best),
                    };
                    if replace {
                        latest = Some((version, release));
                    }
                }
                if let Some((_, release)) = latest {
                    return validate_release(
                        &release,
                        current_version,
                        platform,
                        UpdateChannel::Nightly,
                        download_root,
                        tag_url_root,
                    );
                }
                if page_len < NIGHTLY_PAGE_SIZE {
                    return Ok(UpdateCheck::Current);
                }
            }
            Ok(UpdateCheck::Current)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectInstallTarget {
    LinuxAppImage(PathBuf),
    MacosAppBundle(PathBuf),
    WindowsInstallDir(PathBuf),
}

impl DirectInstallTarget {
    fn staging_parent(&self) -> Result<&Path, UpdateError> {
        match self {
            Self::LinuxAppImage(path) | Self::MacosAppBundle(path) => path
                .parent()
                .ok_or_else(|| UpdateError::Install("Cannot locate the install directory.".into())),
            Self::WindowsInstallDir(dir) => Ok(dir.as_path()),
        }
    }
}

/// Returns whether the current running installation supports direct in-place
/// replacement for `update`.
pub fn can_direct_update(update: &AvailableUpdate) -> bool {
    update.direct_payload.is_some() && detect_direct_install_target().is_ok()
}

/// Detects the installed application target that can be replaced in place on
/// the current platform.
pub fn detect_direct_install_target() -> Result<DirectInstallTarget, UpdateError> {
    #[cfg(target_os = "linux")]
    {
        let appimage = env::var_os("APPIMAGE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                UpdateError::Install(
                    "Direct updates require the installed Linux AppImage.".into(),
                )
            })?;
        detect_linux_appimage_target(&appimage)
    }
    #[cfg(target_os = "macos")]
    {
        let exe = env::current_exe().map_err(|error| {
            UpdateError::Install(format!("Could not locate the running app: {error}"))
        })?;
        detect_macos_bundle_target(&exe)
    }
    #[cfg(target_os = "windows")]
    {
        let exe = env::current_exe().map_err(|error| {
            UpdateError::Install(format!("Could not locate the running app: {error}"))
        })?;
        detect_windows_install_target(&exe)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err(UpdateError::UnsupportedPlatform)
    }
}

#[cfg(any(target_os = "linux", test))]
fn detect_linux_appimage_target(appimage: &Path) -> Result<DirectInstallTarget, UpdateError> {
    let meta = fs::symlink_metadata(appimage).map_err(|error| {
        UpdateError::Install(format!("Installed AppImage is not accessible: {error}"))
    })?;
    if !meta.file_type().is_file() {
        return Err(UpdateError::Install(
            "Installed AppImage path must be a regular file.".into(),
        ));
    }
    let parent = appimage.parent().ok_or_else(|| {
        UpdateError::Install("Installed AppImage has no parent directory.".into())
    })?;
    verify_directory_writable(parent)?;
    Ok(DirectInstallTarget::LinuxAppImage(appimage.to_path_buf()))
}

#[cfg(any(target_os = "macos", test))]
fn detect_macos_bundle_target(exe: &Path) -> Result<DirectInstallTarget, UpdateError> {
    let macos_dir = exe
        .parent()
        .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("MacOS"))
        .ok_or_else(|| {
            UpdateError::Install("Direct updates require running from an installed .app bundle.".into())
        })?;
    let contents_dir = macos_dir
        .parent()
        .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("Contents"))
        .ok_or_else(|| {
            UpdateError::Install("Direct updates require running from an installed .app bundle.".into())
        })?;
    let app_bundle = contents_dir
        .parent()
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("app"))
        .ok_or_else(|| {
            UpdateError::Install("Direct updates require running from an installed .app bundle.".into())
        })?;
    if app_bundle
        .to_string_lossy()
        .contains("/AppTranslocation/")
    {
        return Err(UpdateError::Install(
            "Move Emc² into Applications before installing updates directly.".into(),
        ));
    }
    let meta = fs::symlink_metadata(app_bundle).map_err(|error| {
        UpdateError::Install(format!("Installed app bundle is not accessible: {error}"))
    })?;
    if !meta.file_type().is_dir() {
        return Err(UpdateError::Install(
            "Installed app bundle must be a regular directory.".into(),
        ));
    }
    let parent = app_bundle.parent().ok_or_else(|| {
        UpdateError::Install("Installed app bundle has no parent directory.".into())
    })?;
    verify_directory_writable(parent)?;
    Ok(DirectInstallTarget::MacosAppBundle(app_bundle.to_path_buf()))
}

#[cfg(any(target_os = "windows", test))]
fn detect_windows_install_target(exe: &Path) -> Result<DirectInstallTarget, UpdateError> {
    let install_dir = exe.parent().ok_or_else(|| {
        UpdateError::Install("Cannot locate the Windows installation directory.".into())
    })?;
    for required in ["Emc2.exe", "emc2-gpui-prototype.exe", "emc2-mail-service.exe"] {
        let candidate = install_dir.join(required);
        let meta = fs::symlink_metadata(&candidate).map_err(|_| {
            UpdateError::Install(
                "Direct updates require an installed Emc² directory.".into(),
            )
        })?;
        if !meta.file_type().is_file() {
            return Err(UpdateError::Install(
                "Direct updates require regular installed binaries.".into(),
            ));
        }
    }
    verify_directory_writable(install_dir)?;
    Ok(DirectInstallTarget::WindowsInstallDir(
        install_dir.to_path_buf(),
    ))
}

fn verify_directory_writable(dir: &Path) -> Result<(), UpdateError> {
    let probe = unique_temp_path(dir, ".emc2-update-probe");
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe);
    match result {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(error) => Err(UpdateError::Install(format!(
            "Install folder {} is not writable: {error}",
            dir.display()
        ))),
    }
}

fn unique_temp_path(dir: &Path, prefix: &str) -> PathBuf {
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{prefix}-{}-{sequence}", std::process::id()))
}

fn unique_temp_path_for_asset(dir: &Path, prefix: &str, asset_name: &str) -> PathBuf {
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let ext = Path::new(asset_name)
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric()));
    match ext {
        Some(ext) => dir.join(format!("{prefix}-{}-{sequence}.{ext}", std::process::id())),
        None => dir.join(format!("{prefix}-{}-{sequence}", std::process::id())),
    }
}

/// Parses a `SHA256SUMS.txt` manifest and returns the lowercase 64-char SHA-256
/// digest for `asset_name`. Rejects malformed lines, duplicate entries, or
/// missing digests.
pub fn parse_sha256_for_asset(
    checksums_text: &str,
    asset_name: &str,
) -> Result<String, UpdateError> {
    let mut matched: Option<String> = None;
    for raw_line in checksums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, |ch: char| ch == ' ' || ch == '\t');
        let digest = parts.next().unwrap_or("");
        let remainder = parts.next().unwrap_or("").trim_start_matches([' ', '\t']);
        let name = remainder.strip_prefix('*').unwrap_or(remainder);
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) || name.is_empty() {
            return Err(UpdateError::Checksum(
                "SHA256SUMS.txt contains an invalid checksum line.".into(),
            ));
        }
        if name == asset_name {
            if matched.is_some() {
                return Err(UpdateError::Checksum(format!(
                    "SHA256SUMS.txt lists duplicate entries for {asset_name}."
                )));
            }
            matched = Some(digest.to_ascii_lowercase());
        }
    }
    matched.ok_or_else(|| {
        UpdateError::Checksum(format!("SHA256SUMS.txt has no entry for {asset_name}."))
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn read_text_bounded(
    response: ureq::http::Response<ureq::Body>,
    limit: u64,
) -> Result<String, UpdateError> {
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| UpdateError::Network(error.to_string()))?;
    if bytes.len() as u64 > limit {
        return Err(UpdateError::Metadata(
            "Checksum manifest exceeded size limit.".into(),
        ));
    }
    String::from_utf8(bytes)
        .map_err(|error| UpdateError::Checksum(format!("SHA256SUMS.txt is not valid UTF-8: {error}")))
}

fn create_private_temp_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn create_private_staging_dir(parent: &Path) -> Result<PathBuf, UpdateError> {
    let dir = unique_temp_path(parent, ".emc2-update-stage");
    fs::create_dir(&dir).map_err(|error| {
        UpdateError::Install(format!("Could not create staging directory: {error}"))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

/// Downloads `SHA256SUMS.txt` and the direct update payload into
/// `destination_dir`, streaming with strict size bounds and verifying the
/// SHA-256 digest before returning the staged file path.
pub fn download_and_verify_payload<F>(
    payload: &DirectUpdatePayload,
    destination_dir: &Path,
    require_https: bool,
    mut on_stage: F,
) -> Result<PathBuf, UpdateError>
where
    F: FnMut(UpdateInstallStage),
{
    if payload.size == 0 || payload.size > MAX_INSTALLER_SIZE {
        return Err(UpdateError::Candidate(
            "Direct update payload size is out of bounds.".into(),
        ));
    }
    if require_https
        && (!payload.checksums_url.starts_with("https://")
            || !payload.download_url.starts_with("https://"))
    {
        return Err(UpdateError::Candidate(
            "Direct update URLs must use HTTPS.".into(),
        ));
    }

    on_stage(UpdateInstallStage::Downloading);
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(DOWNLOAD_TIMEOUT))
            .https_only(require_https)
            .build(),
    );

    let user_agent = format!("Emc2/{}", app_version());
    let checksums_response = agent
        .get(&payload.checksums_url)
        .header("User-Agent", &user_agent)
        .call()
        .map_err(|error| UpdateError::Network(error.to_string()))?;
    let checksums_text = read_text_bounded(checksums_response, MAX_METADATA_BYTES)?;
    let expected_sha256 = parse_sha256_for_asset(&checksums_text, &payload.asset_name)?;

    let payload_response = agent
        .get(&payload.download_url)
        .header("User-Agent", &user_agent)
        .call()
        .map_err(|error| UpdateError::Network(error.to_string()))?;

    let staged_path =
        unique_temp_path_for_asset(destination_dir, ".emc2-update-payload", &payload.asset_name);
    let download_result = (|| -> Result<String, UpdateError> {
        let mut file = create_private_temp_file(&staged_path).map_err(|error| {
            UpdateError::Install(format!("Could not create download file: {error}"))
        })?;
        let mut reader = payload_response.into_body().into_reader();
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|error| UpdateError::Network(error.to_string()))?;
            if read == 0 {
                break;
            }
            written = written.saturating_add(read as u64);
            if written > payload.size || written > MAX_INSTALLER_SIZE {
                return Err(UpdateError::Checksum(
                    "Downloaded update payload exceeded expected size.".into(),
                ));
            }
            hasher.update(&buffer[..read]);
            file.write_all(&buffer[..read]).map_err(|error| {
                UpdateError::Install(format!("Could not write downloaded update: {error}"))
            })?;
        }
        file.sync_all().map_err(|error| {
            UpdateError::Install(format!("Could not flush downloaded update: {error}"))
        })?;
        on_stage(UpdateInstallStage::Verifying);
        if written != payload.size {
            return Err(UpdateError::Checksum(format!(
                "Downloaded update size mismatch (expected {} bytes, got {written}).",
                payload.size
            )));
        }
        Ok(hex_encode(&hasher.finalize()))
    })();

    match download_result {
        Ok(actual_sha256) if actual_sha256 == expected_sha256 => Ok(staged_path),
        Ok(_) => {
            let _ = fs::remove_file(&staged_path);
            Err(UpdateError::Checksum(
                "Downloaded update checksum did not match SHA256SUMS.txt.".into(),
            ))
        }
        Err(error) => {
            let _ = fs::remove_file(&staged_path);
            Err(error)
        }
    }
}

enum PreparedDirectUpdateInner {
    #[cfg(target_os = "linux")]
    LinuxAppImage {
        target: PathBuf,
        staged_payload: PathBuf,
    },
    #[cfg(target_os = "macos")]
    MacosAppBundle {
        app_bundle: PathBuf,
        staged_app: PathBuf,
        staging_dir: PathBuf,
    },
    #[cfg(target_os = "windows")]
    WindowsInstallDir {
        install_dir: PathBuf,
        staging_dir: PathBuf,
        script_path: PathBuf,
        version: String,
    },
}

/// A verified, staged direct update ready to be committed and relaunched.
/// Dropping without calling [`commit_direct_update`] automatically removes
/// staged temporary files and leaves the installed app untouched.
pub struct PreparedDirectUpdate {
    inner: Option<PreparedDirectUpdateInner>,
}

impl PreparedDirectUpdate {
    fn new(inner: PreparedDirectUpdateInner) -> Self {
        Self { inner: Some(inner) }
    }

    /// Removes temporary staged files without modifying the installed app.
    pub fn discard(mut self) {
        self.cleanup();
    }

    fn cleanup(&mut self) {
        if let Some(inner) = self.inner.take() {
            match inner {
                #[cfg(target_os = "linux")]
                PreparedDirectUpdateInner::LinuxAppImage { staged_payload, .. } => {
                    let _ = fs::remove_file(&staged_payload);
                }
                #[cfg(target_os = "macos")]
                PreparedDirectUpdateInner::MacosAppBundle { staging_dir, .. } => {
                    let _ = fs::remove_dir_all(&staging_dir);
                }
                #[cfg(target_os = "windows")]
                PreparedDirectUpdateInner::WindowsInstallDir { staging_dir, .. } => {
                    let _ = fs::remove_dir_all(&staging_dir);
                }
            }
        }
    }
}

impl Drop for PreparedDirectUpdate {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Downloads, verifies, and stages a direct in-place update without touching
/// the installed app or arming the restart helper. Call [`commit_direct_update`]
/// after verifying the UI is safe to quit, or [`PreparedDirectUpdate::discard`]
/// to cancel cleanly.
pub fn prepare_direct_update<F>(
    update: &AvailableUpdate,
    mut on_stage: F,
) -> Result<PreparedDirectUpdate, UpdateError>
where
    F: FnMut(UpdateInstallStage),
{
    let target = detect_direct_install_target()?;
    let payload = update.direct_payload.as_ref().ok_or_else(|| {
        UpdateError::Install(
            "This release does not include a direct update payload. Use Download instead.".into(),
        )
    })?;
    let staging_parent = target.staging_parent()?.to_path_buf();
    let staged_payload =
        download_and_verify_payload(payload, &staging_parent, true, &mut on_stage)?;

    on_stage(UpdateInstallStage::Applying);
    let prepared = match target {
        DirectInstallTarget::LinuxAppImage(target_path) => {
            #[cfg(target_os = "linux")]
            {
                Ok(PreparedDirectUpdate::new(
                    PreparedDirectUpdateInner::LinuxAppImage {
                        target: target_path,
                        staged_payload: staged_payload.clone(),
                    },
                ))
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = target_path;
                Err(UpdateError::UnsupportedPlatform)
            }
        }
        DirectInstallTarget::MacosAppBundle(app_bundle) => {
            #[cfg(target_os = "macos")]
            {
                prepare_macos_dmg_update(&app_bundle, &staged_payload)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = app_bundle;
                Err(UpdateError::UnsupportedPlatform)
            }
        }
        DirectInstallTarget::WindowsInstallDir(install_dir) => {
            #[cfg(target_os = "windows")]
            {
                prepare_windows_zip_update(&install_dir, &staged_payload, &update.version)
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = install_dir;
                Err(UpdateError::UnsupportedPlatform)
            }
        }
    };

    if prepared.is_err() {
        let _ = fs::remove_file(&staged_payload);
    }
    prepared
}

/// Commits a previously staged direct update and spawns the external helper to
/// complete replacement, rollback on failure, and relaunch. After this returns
/// `Ok(())`, the caller should call [`request_app_quit_for_update`] and exit
/// immediately.
pub fn commit_direct_update(mut prepared: PreparedDirectUpdate) -> Result<(), UpdateError> {
    let Some(inner) = prepared.inner.take() else {
        return Err(UpdateError::Install(
            "Staged update was already consumed.".into(),
        ));
    };
    match inner {
        #[cfg(target_os = "linux")]
        PreparedDirectUpdateInner::LinuxAppImage {
            target,
            staged_payload,
        } => {
            let result = commit_linux_appimage_update(&target, &staged_payload);
            if result.is_err() {
                let _ = fs::remove_file(&staged_payload);
            }
            result
        }
        #[cfg(target_os = "macos")]
        PreparedDirectUpdateInner::MacosAppBundle {
            app_bundle,
            staged_app,
            staging_dir,
        } => commit_macos_dmg_update(&app_bundle, &staged_app, &staging_dir),
        #[cfg(target_os = "windows")]
        PreparedDirectUpdateInner::WindowsInstallDir {
            install_dir,
            staging_dir,
            script_path,
            version,
        } => commit_windows_zip_update(&install_dir, &staging_dir, &script_path, &version),
    }
}

/// Signals to an external update helper (when `EMC2_UPDATE_READY_FILE` is set)
/// that the updated GPUI window has initialized and opened successfully so the
/// helper can retire the rollback backup.
pub fn signal_update_ready() {
    static SIGNALED: std::sync::Once = std::sync::Once::new();
    SIGNALED.call_once(|| {
        if let Some(ready_path) = env::var_os("EMC2_UPDATE_READY_FILE").filter(|v| !v.is_empty()) {
            let _ = fs::write(ready_path, b"ready\n");
        }
    });
}

/// Requests a clean shutdown of any host wrapper (such as the Windows tray
/// launcher) before the GPUI process exits for an in-place update.
pub fn request_app_quit_for_update() {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
        let class_name: Vec<u16> = "Emc2.GpuiPreview.Tray.v1"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let hwnd = FindWindowW(class_name.as_ptr(), std::ptr::null());
            if !hwnd.is_null() {
                let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn replace_linux_appimage_with_backup(
    target: &Path,
    staged_payload: &Path,
) -> Result<PathBuf, UpdateError> {
    let parent = target.parent().ok_or_else(|| {
        UpdateError::Install("Installed AppImage has no parent directory.".into())
    })?;
    let target_meta = fs::symlink_metadata(target).map_err(|error| {
        UpdateError::Install(format!("Could not inspect installed AppImage: {error}"))
    })?;
    if !target_meta.file_type().is_file() {
        return Err(UpdateError::Install(
            "Installed AppImage path must be a regular file.".into(),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged_payload, fs::Permissions::from_mode(0o755)).map_err(
            |error| {
                UpdateError::Install(format!(
                    "Could not mark downloaded AppImage executable: {error}"
                ))
            },
        )?;
    }

    let backup_path = unique_temp_path(parent, ".emc2-update-backup");
    fs::copy(target, &backup_path).map_err(|error| {
        UpdateError::Install(format!("Could not create rollback backup: {error}"))
    })?;
    let _ = fs::set_permissions(&backup_path, target_meta.permissions());

    if let Err(error) = fs::rename(staged_payload, target) {
        let _ = fs::remove_file(&backup_path);
        return Err(UpdateError::Install(format!(
            "Could not replace installed AppImage: {error}"
        )));
    }
    Ok(backup_path)
}

#[cfg(any(target_os = "linux", test))]
fn rollback_linux_appimage(target: &Path, backup_path: &Path) -> Result<(), UpdateError> {
    fs::rename(backup_path, target).map_err(|error| {
        UpdateError::Install(format!("Could not restore previous AppImage: {error}"))
    })
}

#[cfg(target_os = "linux")]
fn commit_linux_appimage_update(
    target: &Path,
    staged_payload: &Path,
) -> Result<(), UpdateError> {
    let backup_path = replace_linux_appimage_with_backup(target, staged_payload)?;

    let pid = std::process::id().to_string();
    let launch_args: Vec<_> = env::args_os().skip(1).collect();
    let script = r#"
pid="$1"
target="$2"
backup="$3"
shift 3
i=0
while kill -0 "$pid" 2>/dev/null; do
  i=$((i + 1))
  if [ "$i" -ge 400 ]; then
    if [ -f "$backup" ]; then
      mv -f -- "$backup" "$target"
    fi
    exit 1
  fi
  sleep 0.1
done
"$target" "$@" >/dev/null 2>&1 &
new_pid=$!
sleep 1
if kill -0 "$new_pid" 2>/dev/null; then
  rm -f -- "$backup"
  exit 0
fi
if [ -f "$backup" ]; then
  if mv -f -- "$backup" "$target"; then
    "$target" "$@" >/dev/null 2>&1 &
  fi
fi
exit 1
"#;

    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(script)
        .arg("emc2-updater")
        .arg(&pid)
        .arg(target)
        .arg(&backup_path)
        .args(&launch_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let spawn_result = command.spawn();

    if let Err(error) = spawn_result {
        return match rollback_linux_appimage(target, &backup_path) {
            Ok(()) => Err(UpdateError::Install(format!(
                "Could not launch restart helper (previous version restored): {error}"
            ))),
            Err(rollback_error) => Err(UpdateError::Install(format!(
                "Could not launch restart helper ({error}), and restoring backup at {} failed: {rollback_error}",
                backup_path.display()
            ))),
        };
    }
    Ok(())
}

#[cfg(target_os = "macos")]
struct DmgMountGuard(PathBuf);

#[cfg(target_os = "macos")]
impl Drop for DmgMountGuard {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(&self.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "macos")]
fn prepare_macos_dmg_update(
    app_bundle: &Path,
    staged_dmg: &Path,
) -> Result<PreparedDirectUpdate, UpdateError> {
    let parent = app_bundle.parent().ok_or_else(|| {
        UpdateError::Install("Installed app bundle has no parent directory.".into())
    })?;
    let staging_dir = create_private_staging_dir(parent)?;
    let mount_point = staging_dir.join("mount");
    fs::create_dir(&mount_point).map_err(|error| {
        let _ = fs::remove_dir_all(&staging_dir);
        UpdateError::Install(format!("Could not create DMG mount directory: {error}"))
    })?;

    let attach_status = Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount_point)
        .arg(staged_dmg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| {
            let _ = fs::remove_dir_all(&staging_dir);
            UpdateError::Install(format!("Could not run hdiutil to mount update: {error}"))
        })?;
    if !attach_status.success() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(UpdateError::Install(
            "Could not mount downloaded macOS update image.".into(),
        ));
    }

    let mount_guard = DmgMountGuard(mount_point.clone());
    let source_app = mount_point.join("Emc².app");
    let source_meta = fs::symlink_metadata(&source_app).map_err(|_| {
        UpdateError::Install("Downloaded DMG does not contain Emc².app.".into())
    })?;
    if !source_meta.file_type().is_dir() {
        return Err(UpdateError::Install(
            "Downloaded Emc².app must be a regular directory.".into(),
        ));
    }
    for bin in ["Contents/MacOS/Emc2", "Contents/MacOS/emc2-mail-service"] {
        let meta = fs::symlink_metadata(source_app.join(bin)).map_err(|_| {
            UpdateError::Install(format!("Downloaded Emc².app is missing {bin}."))
        })?;
        if !meta.file_type().is_file() {
            return Err(UpdateError::Install(format!(
                "Downloaded Emc².app has invalid {bin}."
            )));
        }
    }

    let staged_app = staging_dir.join("Emc².app");
    let ditto_status = Command::new("/usr/bin/ditto")
        .arg(&source_app)
        .arg(&staged_app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| {
            UpdateError::Install(format!("Could not copy staged macOS app bundle: {error}"))
        })?;
    drop(mount_guard);
    let _ = fs::remove_file(staged_dmg);

    if !ditto_status.success() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(UpdateError::Install(
            "Could not stage updated macOS app bundle.".into(),
        ));
    }

    let codesign_status = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&staged_app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| {
            let _ = fs::remove_dir_all(&staging_dir);
            UpdateError::Install(format!("Could not verify macOS code signature: {error}"))
        })?;
    if !codesign_status.success() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(UpdateError::Install(
            "Updated macOS app bundle failed code signature verification.".into(),
        ));
    }

    Ok(PreparedDirectUpdate::new(
        PreparedDirectUpdateInner::MacosAppBundle {
            app_bundle: app_bundle.to_path_buf(),
            staged_app,
            staging_dir,
        },
    ))
}

#[cfg(target_os = "macos")]
fn commit_macos_dmg_update(
    app_bundle: &Path,
    staged_app: &Path,
    staging_dir: &Path,
) -> Result<(), UpdateError> {
    let pid = std::process::id().to_string();
    let script = r#"
pid="$1"
target="$2"
staged="$3"
stage_dir="$4"
backup="$stage_dir/previous.app"
i=0
while kill -0 "$pid" 2>/dev/null; do
  i=$((i + 1))
  if [ "$i" -ge 400 ]; then
    rm -rf -- "$stage_dir"
    exit 1
  fi
  sleep 0.1
done
if ! mv -- "$target" "$backup"; then
  rm -rf -- "$stage_dir"
  exit 1
fi
if ! mv -- "$staged" "$target"; then
  if mv -- "$backup" "$target" 2>/dev/null; then
    /usr/bin/open -n "$target" 2>/dev/null || true
    rm -rf -- "$stage_dir"
  fi
  exit 1
fi
if /usr/bin/open -n "$target"; then
  sleep 2
  if /bin/ps -axo command= | EMC2_EXPECTED_BIN="$target/Contents/MacOS/Emc2" /usr/bin/awk 'BEGIN { b = ENVIRON["EMC2_EXPECTED_BIN"]; if (b == "") exit 1 } $0 == b || index($0, b " ") == 1 { found = 1; exit } END { exit(found ? 0 : 1) }'; then
    rm -rf -- "$stage_dir"
    exit 0
  fi
fi
rm -rf -- "$target"
if mv -- "$backup" "$target" 2>/dev/null; then
  /usr/bin/open -n "$target" 2>/dev/null || true
  rm -rf -- "$stage_dir"
fi
exit 1
"#;

    let spawn_result = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("emc2-updater")
        .arg(&pid)
        .arg(app_bundle)
        .arg(staged_app)
        .arg(staging_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    if let Err(error) = spawn_result {
        let _ = fs::remove_dir_all(staging_dir);
        return Err(UpdateError::Install(format!(
            "Could not launch macOS update helper: {error}"
        )));
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
fn validate_windows_staged_dir(staged_new_dir: &Path) -> Result<(), UpdateError> {
    let expected: HashSet<&str> = WINDOWS_UPDATE_FILES.into_iter().collect();
    let mut seen = HashSet::new();
    let entries = fs::read_dir(staged_new_dir).map_err(|error| {
        UpdateError::Install(format!("Could not read staged update directory: {error}"))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            UpdateError::Install(format!("Could not inspect staged update entry: {error}"))
        })?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| UpdateError::Install("Staged update contains a non-UTF-8 file name.".into()))?;
        if !expected.contains(name.as_str()) {
            return Err(UpdateError::Install(format!(
                "Staged Windows update contains unexpected file: {name}"
            )));
        }
        let meta = fs::symlink_metadata(entry.path()).map_err(|error| {
            UpdateError::Install(format!("Could not stat staged file {name}: {error}"))
        })?;
        if !meta.file_type().is_file() || meta.len() == 0 {
            return Err(UpdateError::Install(format!(
                "Staged Windows update entry {name} is not a non-empty regular file."
            )));
        }
        seen.insert(name);
    }
    if seen.len() != expected.len() {
        return Err(UpdateError::Install(
            "Staged Windows update is missing required application files.".into(),
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn prepare_windows_zip_update(
    install_dir: &Path,
    staged_zip: &Path,
    version: &str,
) -> Result<PreparedDirectUpdate, UpdateError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let staging_dir = create_private_staging_dir(install_dir)?;
    let staged_new = staging_dir.join("new");
    let staged_backup = staging_dir.join("backup");
    fs::create_dir(&staged_new).map_err(|error| {
        let _ = fs::remove_dir_all(&staging_dir);
        UpdateError::Install(format!("Could not create Windows staging directory: {error}"))
    })?;
    fs::create_dir(&staged_backup).map_err(|error| {
        let _ = fs::remove_dir_all(&staging_dir);
        UpdateError::Install(format!("Could not create Windows backup directory: {error}"))
    })?;

    let expand_status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "Expand-Archive -LiteralPath $env:EMC2_UPDATE_ZIP -DestinationPath $env:EMC2_UPDATE_NEW -Force",
        ])
        .env("EMC2_UPDATE_ZIP", staged_zip)
        .env("EMC2_UPDATE_NEW", &staged_new)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| {
            let _ = fs::remove_dir_all(&staging_dir);
            UpdateError::Install(format!("Could not extract Windows update archive: {error}"))
        })?;
    let _ = fs::remove_file(staged_zip);
    if !expand_status.success() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(UpdateError::Install(
            "Could not extract Windows update archive.".into(),
        ));
    }

    if let Err(error) = validate_windows_staged_dir(&staged_new) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(error);
    }

    let script_path = staging_dir.join("apply-update.ps1");
    let script = r#"
$ErrorActionPreference = 'Stop'
$installDir = $env:EMC2_UPDATE_INSTALL_DIR
$stagingDir = $env:EMC2_UPDATE_STAGING_DIR
$newDir = Join-Path $stagingDir 'new'
$backupDir = Join-Path $stagingDir 'backup'
$readyFile = Join-Path $stagingDir 'ready.ok'
$version = $env:EMC2_UPDATE_VERSION
$profile = $env:EMC2_UPDATE_PROFILE
$files = @('Emc2.exe', 'emc2-gpui-prototype.exe', 'emc2-mail-service.exe', 'icon.ico')
$normInstall = ([System.IO.Path]::GetFullPath($installDir).TrimEnd('\') + '\').ToLowerInvariant()
$launchArgs = if ($profile) {
    $escapedProfile = ($profile -replace '(\\*)"', '$1$1\"') -replace '(\\+)$', '$1$1'
    @('--profile', "`"$escapedProfile`"")
} else { @() }

function Stop-InstallProcesses {
    $running = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        try {
            $p = $_.Path
            $p -and $p.ToLowerInvariant().StartsWith($normInstall)
        } catch {
            $false
        }
    })
    foreach ($p in $running) {
        try { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } catch {}
    }
    for ($w = 0; $w -lt 50; $w++) {
        $still = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
            try {
                $p = $_.Path
                $p -and $p.ToLowerInvariant().StartsWith($normInstall)
            } catch {
                $false
            }
        })
        if ($still.Count -eq 0) { break }
        Start-Sleep -Milliseconds 100
    }
}

$exited = $false
for ($i = 0; $i -lt 300; $i++) {
    $running = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        try {
            $p = $_.Path
            $p -and $p.ToLowerInvariant().StartsWith($normInstall)
        } catch {
            $false
        }
    })
    if ($running.Count -eq 0) {
        $exited = $true
        break
    }
    Start-Sleep -Milliseconds 100
}
if (-not $exited) {
    Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    exit 1
}

$backedUp = @()
$placed = @()
try {
    foreach ($f in $files) {
        $dst = Join-Path $installDir $f
        $bak = Join-Path $backupDir $f
        if (Test-Path -LiteralPath $dst) {
            Move-Item -LiteralPath $dst -Destination $bak -Force
            $backedUp += $f
        }
    }
    foreach ($f in $files) {
        $src = Join-Path $newDir $f
        $dst = Join-Path $installDir $f
        Move-Item -LiteralPath $src -Destination $dst -Force
        $placed += $f
    }
    if (Test-Path -LiteralPath $readyFile) {
        Remove-Item -LiteralPath $readyFile -Force -ErrorAction SilentlyContinue
    }
    $launcher = Join-Path $installDir 'Emc2.exe'
    $env:EMC2_UPDATE_READY_FILE = $readyFile
    try {
        if ($launchArgs.Count -gt 0) {
            $proc = Start-Process -FilePath $launcher -ArgumentList $launchArgs -WorkingDirectory $installDir -PassThru
        } else {
            $proc = Start-Process -FilePath $launcher -WorkingDirectory $installDir -PassThru
        }
    } finally {
        Remove-Item Env:EMC2_UPDATE_READY_FILE -ErrorAction SilentlyContinue
    }

    $ready = $false
    for ($w = 0; $w -lt 350; $w++) {
        if (Test-Path -LiteralPath $readyFile) {
            $ready = $true
            break
        }
        if (-not $proc -or $proc.HasExited) {
            break
        }
        Start-Sleep -Milliseconds 100
    }
    if ($ready) {
        $regPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Emc2-GPUI'
        if (Test-Path -LiteralPath $regPath) {
            $props = Get-ItemProperty -LiteralPath $regPath -ErrorAction SilentlyContinue
            $regLoc = if ($props -and $props.InstallLocation) { ([System.IO.Path]::GetFullPath($props.InstallLocation).TrimEnd('\') + '\').ToLowerInvariant() } else { '' }
            if (-not $regLoc -or $regLoc -eq $normInstall) {
                Set-ItemProperty -LiteralPath $regPath -Name 'DisplayVersion' -Value $version -ErrorAction SilentlyContinue
            }
        }
        Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
        exit 0
    }
    Stop-InstallProcesses
    throw 'Updated Emc2.exe failed to become ready within the startup deadline.'
} catch {
    Stop-InstallProcesses
    $restoredAll = $true
    foreach ($f in $placed) {
        if ($backedUp -notcontains $f) {
            $dst = Join-Path $installDir $f
            if (Test-Path -LiteralPath $dst) {
                try {
                    Remove-Item -LiteralPath $dst -Force
                } catch {
                    $restoredAll = $false
                }
            }
        }
    }
    foreach ($f in $backedUp) {
        $dst = Join-Path $installDir $f
        $bak = Join-Path $backupDir $f
        if (Test-Path -LiteralPath $bak) {
            try {
                if (Test-Path -LiteralPath $dst) {
                    Remove-Item -LiteralPath $dst -Force -ErrorAction SilentlyContinue
                }
                Move-Item -LiteralPath $bak -Destination $dst -Force
            } catch {
                $restoredAll = $false
            }
        }
    }
    $launcher = Join-Path $installDir 'Emc2.exe'
    if (Test-Path -LiteralPath $launcher) {
        if ($launchArgs.Count -gt 0) {
            Start-Process -FilePath $launcher -ArgumentList $launchArgs -WorkingDirectory $installDir -ErrorAction SilentlyContinue | Out-Null
        } else {
            Start-Process -FilePath $launcher -WorkingDirectory $installDir -ErrorAction SilentlyContinue | Out-Null
        }
    }
    if ($restoredAll) {
        Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    exit 1
}
"#;
    fs::write(&script_path, script).map_err(|error| {
        let _ = fs::remove_dir_all(&staging_dir);
        UpdateError::Install(format!("Could not write Windows update helper: {error}"))
    })?;

    Ok(PreparedDirectUpdate::new(
        PreparedDirectUpdateInner::WindowsInstallDir {
            install_dir: install_dir.to_path_buf(),
            staging_dir,
            script_path,
            version: version.to_owned(),
        },
    ))
}

#[cfg(target_os = "windows")]
fn commit_windows_zip_update(
    install_dir: &Path,
    staging_dir: &Path,
    script_path: &Path,
    version: &str,
) -> Result<(), UpdateError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let mut command = Command::new("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script_path)
        .env("EMC2_UPDATE_INSTALL_DIR", install_dir)
        .env("EMC2_UPDATE_STAGING_DIR", staging_dir)
        .env("EMC2_UPDATE_VERSION", version)
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(profile) = env::var_os("EMC2_TRAY_PROFILE").filter(|v| !v.is_empty()) {
        command.env("EMC2_UPDATE_PROFILE", profile);
    }

    let spawn_result = command.spawn();

    if let Err(error) = spawn_result {
        let _ = fs::remove_dir_all(staging_dir);
        return Err(UpdateError::Install(format!(
            "Could not start Windows update helper: {error}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        thread,
    };

    #[test]
    fn app_version_comes_from_package_json() {
        let version = app_version();
        assert!(parse_version(version, false).is_some(), "version={version}");
        assert_ne!(version, "0.1.0");
    }

    #[test]
    fn version_comparison_matches_adr_0161_rules() {
        assert!(is_higher_stable_version("0.5.1", "0.5.0"));
        assert!(!is_higher_stable_version("0.5.0", "0.5.0"));
        assert!(!is_higher_stable_version(
            "0.5.0",
            "0.5.1-nightly.20261209.10"
        ));
        assert!(is_higher_stable_version(
            "0.5.1",
            "0.5.1-nightly.20261209.10"
        ));

        assert!(is_higher_nightly_version(
            "0.5.1-nightly.20261209.10",
            "0.5.0"
        ));
        assert!(!is_higher_nightly_version(
            "0.5.0-nightly.20261209.10",
            "0.5.0"
        ));
        assert!(is_higher_nightly_version(
            "0.5.1-nightly.20261209.11",
            "0.5.1-nightly.20261209.10"
        ));
        assert!(is_higher_nightly_version(
            "0.5.1-nightly.20261210.1",
            "0.5.1-nightly.20261209.99"
        ));
        assert!(!is_higher_nightly_version(
            "0.5.1-nightly.20261209.10",
            "0.5.1-nightly.20261209.10"
        ));
        assert!(!is_higher_nightly_version(
            "0.5.1-nightly.20261209.10",
            "0.5.1"
        ));
    }

    #[test]
    fn release_version_filtering_separates_stable_and_nightly() {
        assert_eq!(
            update_release_version("v0.5.1", false, UpdateChannel::Stable).as_deref(),
            Some("0.5.1")
        );
        assert_eq!(
            update_release_version("v0.5.1", true, UpdateChannel::Stable),
            None
        );
        assert_eq!(
            update_release_version("v0.5.1-nightly.20261209.42", true, UpdateChannel::Nightly)
                .as_deref(),
            Some("0.5.1-nightly.20261209.42")
        );
        assert_eq!(
            update_release_version("v0.5.1-nightly.20261209.42", true, UpdateChannel::Stable),
            None
        );
        assert_eq!(
            update_release_version("nightly", true, UpdateChannel::Nightly),
            None
        );
    }

    #[test]
    fn channel_preference_defaults_to_stable_and_persists_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let pref = dir.path().join("reader-images");
        assert_eq!(load_channel(Some(&pref)), UpdateChannel::Stable);

        save_channel(&pref, UpdateChannel::Nightly).unwrap();
        assert_eq!(load_channel(Some(&pref)), UpdateChannel::Nightly);
        assert_eq!(
            fs::read_to_string(dir.path().join("update-channel")).unwrap(),
            "nightly"
        );

        save_channel(&pref, UpdateChannel::Stable).unwrap();
        assert_eq!(load_channel(Some(&pref)), UpdateChannel::Stable);
        assert_eq!(
            fs::read_to_string(dir.path().join("update-channel")).unwrap(),
            "stable"
        );
    }

    fn serve_once(body: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn nightly_channel_offers_newer_prerelease_from_stable_install() {
        let version = "0.5.1-nightly.20261209.42";
        let tag = format!("v{version}");
        let asset = Platform::LinuxX64.installer_name(version);
        let payload = serde_json::json!([
            {
                "draft": false,
                "prerelease": false,
                "tag_name": "v0.5.0",
                "assets": []
            },
            {
                "draft": false,
                "prerelease": true,
                "tag_name": tag,
                "assets": [
                    {
                        "name": asset,
                        "size": 1024,
                        "browser_download_url": format!("{DOWNLOAD_ROOT}{tag}/{asset}")
                    }
                ]
            }
        ])
        .to_string();
        let base = serve_once(payload);
        let result = check_updates_at(
            &base,
            DOWNLOAD_ROOT,
            TAG_URL_ROOT,
            "0.5.0",
            Platform::LinuxX64,
            UpdateChannel::Nightly,
        )
        .unwrap();
        assert_eq!(
            result,
            UpdateCheck::Available(AvailableUpdate {
                version: version.to_owned(),
                download_url: format!("{DOWNLOAD_ROOT}{tag}/{asset}"),
                release_url: format!("{TAG_URL_ROOT}{tag}"),
                direct_payload: None,
            })
        );
    }

    #[test]
    fn stable_channel_does_not_downgrade_from_nightly_install() {
        let payload = serde_json::json!({
            "draft": false,
            "prerelease": false,
            "tag_name": "v0.5.0",
            "assets": [
                {
                    "name": "Emc2-0.5.0-linux-x86_64.AppImage",
                    "size": 1024,
                    "browser_download_url": format!("{DOWNLOAD_ROOT}v0.5.0/Emc2-0.5.0-linux-x86_64.AppImage")
                }
            ]
        })
        .to_string();
        let base = serve_once(payload);
        let result = check_updates_at(
            &base,
            DOWNLOAD_ROOT,
            TAG_URL_ROOT,
            "0.5.1-nightly.20261209.42",
            Platform::LinuxX64,
            UpdateChannel::Stable,
        )
        .unwrap();
        assert_eq!(result, UpdateCheck::Current);
    }

    #[test]
    fn direct_asset_names_match_release_artifacts() {
        assert_eq!(
            Platform::WindowsX64.direct_asset_name("0.6.0"),
            "Emc2-0.6.0-win-x64.zip"
        );
        assert_eq!(
            Platform::MacosArm64.direct_asset_name("0.6.0"),
            "Emc2-0.6.0-mac-arm64-gpui.dmg"
        );
        assert_eq!(
            Platform::MacosX64.direct_asset_name("0.6.0"),
            "Emc2-0.6.0-mac-x64-gpui.dmg"
        );
        assert_eq!(
            Platform::LinuxX64.direct_asset_name("0.6.0"),
            "Emc2-0.6.0-linux-x86_64.AppImage"
        );
    }

    #[test]
    fn validate_release_populates_direct_payload_when_checksums_and_asset_exist() {
        let payload = serde_json::json!({
            "draft": false,
            "prerelease": false,
            "tag_name": "v0.6.0",
            "assets": [
                {
                    "name": "Emc2-0.6.0-win-x64.exe",
                    "size": 4096,
                    "browser_download_url": format!("{DOWNLOAD_ROOT}v0.6.0/Emc2-0.6.0-win-x64.exe")
                },
                {
                    "name": "Emc2-0.6.0-win-x64.zip",
                    "size": 2048,
                    "browser_download_url": format!("{DOWNLOAD_ROOT}v0.6.0/Emc2-0.6.0-win-x64.zip")
                },
                {
                    "name": "SHA256SUMS.txt",
                    "size": 256,
                    "browser_download_url": format!("{DOWNLOAD_ROOT}v0.6.0/SHA256SUMS.txt")
                }
            ]
        })
        .to_string();
        let base = serve_once(payload);
        let result = check_updates_at(
            &base,
            DOWNLOAD_ROOT,
            TAG_URL_ROOT,
            "0.5.1",
            Platform::WindowsX64,
            UpdateChannel::Stable,
        )
        .unwrap();
        assert_eq!(
            result,
            UpdateCheck::Available(AvailableUpdate {
                version: "0.6.0".to_owned(),
                download_url: format!("{DOWNLOAD_ROOT}v0.6.0/Emc2-0.6.0-win-x64.exe"),
                release_url: format!("{TAG_URL_ROOT}v0.6.0"),
                direct_payload: Some(DirectUpdatePayload {
                    asset_name: "Emc2-0.6.0-win-x64.zip".to_owned(),
                    download_url: format!("{DOWNLOAD_ROOT}v0.6.0/Emc2-0.6.0-win-x64.zip"),
                    size: 2048,
                    checksums_url: format!("{DOWNLOAD_ROOT}v0.6.0/SHA256SUMS.txt"),
                }),
            })
        );
    }

    #[test]
    fn parse_sha256_for_asset_handles_valid_and_rejects_malformed() {
        let digest = "a".repeat(64);
        let other = "b".repeat(64);
        let manifest = format!("{other}  other.bin\n{digest}  Emc2-0.6.0-win-x64.zip\n");
        assert_eq!(
            parse_sha256_for_asset(&manifest, "Emc2-0.6.0-win-x64.zip").unwrap(),
            digest
        );

        let binary_mode = format!("{digest} *Emc2-0.6.0-linux-x86_64.AppImage\n");
        assert_eq!(
            parse_sha256_for_asset(&binary_mode, "Emc2-0.6.0-linux-x86_64.AppImage").unwrap(),
            digest
        );

        assert!(parse_sha256_for_asset("not-a-digest  file.bin", "file.bin").is_err());
        let dup = format!("{digest}  file.bin\n{digest}  file.bin\n");
        assert!(parse_sha256_for_asset(&dup, "file.bin").is_err());
        assert!(parse_sha256_for_asset(&manifest, "missing.bin").is_err());
    }

    fn serve_files(routes: Vec<(String, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            for _ in 0..routes.len() {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                let _ = reader.read_line(&mut request_line);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let path = request_line.split_whitespace().nth(1).unwrap_or("");
                if let Some((_, body)) = routes.iter().find(|(route, _)| route == path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn download_and_verify_payload_accepts_matching_sha256_and_rejects_bad_checksum() {
        let temp = tempfile::tempdir().unwrap();
        let content = b"verified-appimage-payload-bytes".to_vec();
        let digest = hex_encode(&Sha256::digest(&content));
        let asset_name = "Emc2-0.6.0-linux-x86_64.AppImage";
        let manifest = format!("{digest}  {asset_name}\n").into_bytes();

        let base = serve_files(vec![
            ("/SHA256SUMS.txt".to_owned(), manifest.clone()),
            (format!("/{asset_name}"), content.clone()),
        ]);
        let payload = DirectUpdatePayload {
            asset_name: asset_name.to_owned(),
            download_url: format!("{base}/{asset_name}"),
            size: content.len() as u64,
            checksums_url: format!("{base}/SHA256SUMS.txt"),
        };

        assert!(download_and_verify_payload(&payload, temp.path(), true, |_| {}).is_err());

        let mut stages = Vec::new();
        let staged =
            download_and_verify_payload(&payload, temp.path(), false, |stage| stages.push(stage))
                .unwrap();
        assert_eq!(
            stages,
            vec![UpdateInstallStage::Downloading, UpdateInstallStage::Verifying]
        );
        assert_eq!(staged.extension().and_then(|e| e.to_str()), Some("AppImage"));
        assert_eq!(fs::read(&staged).unwrap(), content);
        let _ = fs::remove_file(&staged);

        // Tampered payload must fail checksum verification and leave no temp file behind.
        let bad_base = serve_files(vec![
            ("/SHA256SUMS.txt".to_owned(), manifest),
            (format!("/{asset_name}"), b"tampered-appimage-payload-bytes".to_vec()),
        ]);
        let bad_payload = DirectUpdatePayload {
            asset_name: asset_name.to_owned(),
            download_url: format!("{bad_base}/{asset_name}"),
            size: content.len() as u64,
            checksums_url: format!("{bad_base}/SHA256SUMS.txt"),
        };
        let err = download_and_verify_payload(&bad_payload, temp.path(), false, |_| {}).unwrap_err();
        assert!(matches!(err, UpdateError::Checksum(_)));
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[test]
    fn linux_appimage_replace_and_rollback_preserves_bytes_and_permissions() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("Emc2.AppImage");
        let staged = temp.path().join("staged.AppImage");
        fs::write(&target, b"old-version-binary").unwrap();
        fs::write(&staged, b"new-version-binary").unwrap();

        let detected = detect_linux_appimage_target(&target).unwrap();
        assert_eq!(detected, DirectInstallTarget::LinuxAppImage(target.clone()));

        let backup = replace_linux_appimage_with_backup(&target, &staged).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new-version-binary");
        assert_eq!(fs::read(&backup).unwrap(), b"old-version-binary");
        assert!(!staged.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }

        rollback_linux_appimage(&target, &backup).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"old-version-binary");
        assert!(!backup.exists());
    }

    #[test]
    fn macos_bundle_target_detection_accepts_installed_and_rejects_translocation() {
        let temp = tempfile::tempdir().unwrap();
        let macos_dir = temp.path().join("Emc².app/Contents/MacOS");
        fs::create_dir_all(&macos_dir).unwrap();
        let exe = macos_dir.join("Emc2");
        fs::write(&exe, b"bin").unwrap();
        let detected = detect_macos_bundle_target(&exe).unwrap();
        assert_eq!(
            detected,
            DirectInstallTarget::MacosAppBundle(temp.path().join("Emc².app"))
        );

        let translocated = PathBuf::from(
            "/private/var/folders/xx/AppTranslocation/1234/d/Emc².app/Contents/MacOS/Emc2",
        );
        assert!(detect_macos_bundle_target(&translocated).is_err());
    }

    #[test]
    fn windows_install_detection_and_staged_dir_validation() {
        let temp = tempfile::tempdir().unwrap();
        for name in WINDOWS_UPDATE_FILES {
            fs::write(temp.path().join(name), b"payload").unwrap();
        }
        let exe = temp.path().join("emc2-gpui-prototype.exe");
        assert_eq!(
            detect_windows_install_target(&exe).unwrap(),
            DirectInstallTarget::WindowsInstallDir(temp.path().to_path_buf())
        );
        validate_windows_staged_dir(temp.path()).unwrap();

        // Extra unexpected file must be rejected.
        fs::write(temp.path().join("unexpected.dll"), b"bad").unwrap();
        assert!(validate_windows_staged_dir(temp.path()).is_err());
        fs::remove_file(temp.path().join("unexpected.dll")).unwrap();

        // Empty required file must be rejected.
        fs::write(temp.path().join("icon.ico"), b"").unwrap();
        assert!(validate_windows_staged_dir(temp.path()).is_err());
    }
}
