//! The sound that goes with a batch of new mail.

use std::path::{Path, PathBuf};

use crate::sidebar_layout::{NotificationPrefs, NotificationSound};

/// Custom sounds the settings page accepts.
pub const AUDIO_TYPES: [&str; 3] = ["wav", "mp3", "ogg"];
const LONGEST: std::time::Duration = std::time::Duration::from_secs(30);

/// Where an imported sound is kept, next to the profile's preferences.
pub fn audio_path(preference: &Path, extension: &str) -> PathBuf {
    preference.with_file_name(format!("gpui-notification-sound.{extension}"))
}

/// The imported sound, if there is one.
pub fn custom_audio(preference: &Path) -> Option<PathBuf> {
    AUDIO_TYPES
        .iter()
        .map(|extension| audio_path(preference, extension))
        .find(|path| path.is_file())
}

/// Plays once for a batch. `announced` means a system notification is already
/// making the system sound.
pub fn play(prefs: &NotificationPrefs, preference: Option<&Path>, announced: bool) {
    match prefs.sound {
        NotificationSound::Off => {}
        NotificationSound::System if announced => {}
        NotificationSound::System => system::chime(),
        NotificationSound::Custom => match preference.and_then(custom_audio) {
            Some(path) => system::play(path),
            None => system::chime(),
        },
    }
}

#[cfg(windows)]
mod system {
    use super::LONGEST;
    use std::{path::PathBuf, sync::Mutex, thread};
    use windows::{
        Foundation::Uri,
        Media::{Core::MediaSource, Playback::MediaPlayer},
        core::{HSTRING, Result},
    };
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_SYSTEM};

    /// The playing sound and a number that tells later sounds apart.
    static PLAYING: Mutex<(u64, Option<MediaPlayer>)> = Mutex::new((0, None));

    /// The mail sound of the user's Windows sound scheme.
    pub fn chime() {
        unsafe {
            PlaySoundW(
                windows_sys::w!("Notification.Mail"),
                std::ptr::null_mut(),
                SND_ALIAS | SND_ASYNC | SND_SYSTEM,
            )
        };
    }

    /// Plays a file, replacing one that is still playing.
    pub fn play(path: PathBuf) {
        thread::spawn(move || {
            let Ok(player) = start(&path) else {
                return chime();
            };
            let turn = {
                let Ok(mut playing) = PLAYING.lock() else {
                    return;
                };
                if let Some(previous) = playing.1.replace(player) {
                    let _ = previous.Close();
                }
                playing.0 += 1;
                playing.0
            };
            thread::sleep(LONGEST);
            if let Ok(mut playing) = PLAYING.lock()
                && playing.0 == turn
                && let Some(player) = playing.1.take()
            {
                let _ = player.Close();
            }
        });
    }

    fn start(path: &std::path::Path) -> Result<MediaPlayer> {
        let source = url::Url::from_file_path(path)
            .map_err(|()| windows::core::Error::empty())
            .and_then(|url| Uri::CreateUri(&HSTRING::from(url.as_str())))
            .and_then(|uri| MediaSource::CreateFromUri(&uri))?;
        let player = MediaPlayer::new()?;
        // A notification is not media the keyboard's play key should control.
        player.CommandManager()?.SetIsEnabled(false)?;
        player.SetSource(&source)?;
        player.Play()?;
        Ok(player)
    }
}

#[cfg(not(windows))]
mod system {
    use super::LONGEST;
    use std::{
        path::PathBuf,
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    pub fn chime() {
        #[cfg(target_os = "macos")]
        run(vec![vec![
            "/usr/bin/afplay".into(),
            "/System/Library/Sounds/Glass.aiff".into(),
        ]]);
        #[cfg(not(target_os = "macos"))]
        run(vec![vec![
            "canberra-gtk-play".into(),
            "-i".into(),
            "message-new-email".into(),
        ]]);
    }

    pub fn play(path: PathBuf) {
        let players: &[&str] = if cfg!(target_os = "macos") {
            &["/usr/bin/afplay"]
        } else {
            &["pw-play", "paplay", "aplay"]
        };
        run(players
            .iter()
            .map(|player| vec![player.into(), path.clone().into_os_string()])
            .collect());
    }

    /// Runs the first player that can play the sound, for at most 30 seconds.
    fn run(players: Vec<Vec<std::ffi::OsString>>) {
        thread::spawn(move || {
            for player in players {
                let Ok(mut child) = Command::new(&player[0])
                    .args(&player[1..])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    continue;
                };
                let end = Instant::now() + LONGEST;
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) if status.success() => return,
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) if Instant::now() >= end => {
                            let _ = child.kill();
                            let _ = child.wait();
                            return;
                        }
                        Ok(None) => thread::sleep(Duration::from_millis(100)),
                    }
                }
            }
        });
    }
}
