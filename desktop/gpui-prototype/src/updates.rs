//! Update channel preference and GitHub release checks for the GPUI desktop app.

use serde::Deserialize;
use std::{
    collections::HashSet,
    fmt,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

pub const CANONICAL_REPO: &str = "collection-of-things/emc2";
const API_BASE: &str = "https://api.github.com/repos/collection-of-things/emc2";
const DOWNLOAD_ROOT: &str = "https://github.com/collection-of-things/emc2/releases/download/";
const TAG_URL_ROOT: &str = "https://github.com/collection-of-things/emc2/releases/tag/";
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
const NIGHTLY_PAGE_SIZE: usize = 20;
const NIGHTLY_MAX_PAGES: usize = 5;
const MAX_ASSETS: usize = 100;
const MAX_INSTALLER_SIZE: u64 = 1024 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: String,
    pub download_url: String,
    pub release_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Current,
    Available(AvailableUpdate),
    Error,
}

impl UpdateStatus {
    pub fn is_checking(&self) -> bool {
        matches!(self, Self::Checking)
    }

    pub fn description(&self, channel: UpdateChannel) -> String {
        match self {
            Self::Idle => "Check for updates to see if this version is current.".to_owned(),
            Self::Checking => "Checking for updates…".to_owned(),
            Self::Current => match channel {
                UpdateChannel::Nightly => "No newer nightly is available.".to_owned(),
                UpdateChannel::Stable => "No newer stable version is available.".to_owned(),
            },
            Self::Available(update) => format!("Update {} is available.", update.version),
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
    Ok(UpdateCheck::Available(AvailableUpdate {
        version,
        download_url: asset.browser_download_url.clone(),
        release_url: format!("{tag_url_root}{}", release.tag_name),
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
}
