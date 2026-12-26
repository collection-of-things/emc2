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

/// Ends a custom sound that is still playing, for when it is replaced or
/// removed.
pub fn stop() {
    system::stop();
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

    /// Ends the playing sound and returns the number of the next one. A sound
    /// that is still loading sees that its own number has passed.
    pub fn stop() -> u64 {
        let Ok(mut playing) = PLAYING.lock() else {
            return 0;
        };
        if let Some(previous) = playing.1.take() {
            let _ = previous.Close();
        }
        playing.0 += 1;
        playing.0
    }

    /// Plays a file, replacing one that is still playing.
    pub fn play(path: PathBuf) {
        let turn = stop();
        thread::spawn(move || {
            let Ok(player) = start(&path) else {
                return chime();
            };
            {
                let Ok(mut playing) = PLAYING.lock() else {
                    return;
                };
                if playing.0 != turn {
                    let _ = player.Close();
                    return;
                }
                playing.1 = Some(player);
            }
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
        ffi::OsString,
        path::PathBuf,
        process::{Command, Stdio},
        sync::atomic::{AtomicU64, Ordering},
        thread,
        time::{Duration, Instant},
    };

    /// The number of the latest sound. An earlier one stops when it changes.
    static TURN: AtomicU64 = AtomicU64::new(0);

    pub fn stop() -> u64 {
        TURN.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn chime() {
        #[cfg(target_os = "macos")]
        run(vec![vec![
            "/usr/bin/afplay".into(),
            "/System/Library/Sounds/Glass.aiff".into(),
        ]]);
        #[cfg(not(target_os = "macos"))]
        {
            let mut players = vec![vec![
                "canberra-gtk-play".into(),
                "-i".into(),
                "message-new-email".into(),
            ]];
            // Many desktops lack that program, so the app has a tone of its own.
            // The runtime directory belongs to this user alone.
            if let Some(folder) = std::env::var_os("XDG_RUNTIME_DIR") {
                let path = PathBuf::from(folder).join("emc2-new-mail.wav");
                if std::fs::write(&path, super::tone()).is_ok() {
                    players.extend(file_players(path));
                }
            }
            run(players);
        }
    }

    pub fn play(path: PathBuf) {
        run(file_players(path).collect());
    }

    fn file_players(path: PathBuf) -> impl Iterator<Item = Vec<OsString>> {
        let players: &[&str] = if cfg!(target_os = "macos") {
            &["/usr/bin/afplay"]
        } else {
            &["pw-play", "paplay", "aplay"]
        };
        players
            .iter()
            .map(move |player| vec![player.into(), path.clone().into_os_string()])
    }

    /// Runs the first player that can play the sound, for at most 30 seconds or
    /// until another sound starts.
    pub(super) fn run(players: Vec<Vec<OsString>>) -> thread::JoinHandle<()> {
        let turn = stop();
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
                        Ok(None)
                            if Instant::now() >= end || TURN.load(Ordering::Relaxed) != turn =>
                        {
                            let _ = child.kill();
                            let _ = child.wait();
                            return;
                        }
                        Ok(None) => thread::sleep(Duration::from_millis(100)),
                    }
                }
            }
        })
    }
}

/// Two soft bell notes as a WAV file, for Linux desktops without a sound theme
/// player.
#[cfg(any(target_os = "linux", test))]
fn tone() -> Vec<u8> {
    const RATE: u32 = 44_100;
    let note = |time: f32, start: f32, pitch: f32| {
        let time = time - start;
        if time < 0. {
            return 0.;
        }
        let wave = |pitch: f32| (std::f32::consts::TAU * pitch * time).sin();
        // A short rise avoids a click.
        (time / 0.005).min(1.) * (-time * 7.).exp() * (wave(pitch) + 0.25 * wave(pitch * 2.))
    };
    let samples = (0..RATE * 9 / 10).flat_map(|index| {
        let time = index as f32 / RATE as f32;
        let level = note(time, 0., 659.26) + note(time, 0.12, 880.);
        ((level * 0.2 * f32::from(i16::MAX)) as i16).to_le_bytes()
    });
    let data: Vec<u8> = samples.collect();
    let size = data.len() as u32;
    let mut file = b"RIFF".to_vec();
    file.extend((size + 36).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes());
    file.extend(b"\x02\0\x10\0data");
    file.extend(size.to_le_bytes());
    file.extend(data);
    file
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tone_is_a_quiet_wave_file_that_fades_out() {
        let file = super::tone();
        assert_eq!((&file[..4], &file[8..16]), (&b"RIFF"[..], &b"WAVEfmt "[..]));
        let size = u32::from_le_bytes(file[40..44].try_into().unwrap()) as usize;
        assert_eq!((file.len(), &file[36..40]), (size + 44, &b"data"[..]));
        let samples: Vec<i32> = file[44..]
            .chunks_exact(2)
            .map(|pair| i32::from(i16::from_le_bytes([pair[0], pair[1]])))
            .collect();
        let loudest = samples.iter().map(|sample| sample.abs()).max().unwrap();
        assert!((4_000..20_000).contains(&loudest), "{loudest}");
        assert!(samples[samples.len() - 100..].iter().all(|s| s.abs() < 200));
    }

    #[cfg(not(windows))]
    #[test]
    fn stopping_ends_a_sound_that_is_playing() {
        let started = std::time::Instant::now();
        let sound = super::system::run(vec![vec!["sleep".into(), "20".into()]]);
        std::thread::sleep(std::time::Duration::from_millis(200));
        super::stop();
        sound.join().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
