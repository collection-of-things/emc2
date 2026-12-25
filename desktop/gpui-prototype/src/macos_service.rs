use base64::{Engine, engine::general_purpose::STANDARD};
use emc2_gpui_prototype::mail::{MailApi, Result};
use security_framework::os::macos::{keychain::SecKeychain, passwords::find_generic_password};
use security_framework_sys::base::errSecItemNotFound;
use std::{
    env,
    ffi::OsStr,
    fs::{self, File},
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const KEYCHAIN_SERVICE: &str = "Emc² GPUI Mail Storage";
const DESKTOP_PORT: u16 = 32145;

pub struct Sidecar {
    child: Child,
    input: Option<ChildStdin>,
    shutdown_timeout: Duration,
    _lock: File,
}

impl Sidecar {
    fn start(profile: &Path, smoke: bool) -> Result<(Self, MailApi)> {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(profile)?;
        let profile = profile.canonicalize()?;
        if smoke && profile.read_dir()?.next().is_some() {
            return Err("Startup checks require an empty synthetic profile.".into());
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(profile.join("gpui.lock"))?;
        lock.try_lock()
            .map_err(|_| "The GPUI profile could not be locked; it may be open.")?;
        let key = if smoke {
            random_key()?
        } else {
            profile_key(&profile)?
        };
        let key = Zeroizing::new(STANDARD.encode(&*key));
        let token = random_key()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let port = if smoke { 0 } else { DESKTOP_PORT };
        let binary = env::current_exe()?.with_file_name("emc2-mail-service");
        let mut child = Command::new(binary)
            .current_dir(&profile)
            .env("MAIL_DATA_DIR", &profile)
            .env("MAIL_DATA_KEY", key.as_str())
            .env("MAIL_DESKTOP_TOKEN", &token)
            .env("MAIL_DESKTOP_SIDECAR", "1")
            .env("MAIL_DESKTOP_DRAIN_ON_EXIT", "1")
            .env("SERVER_PORT", port.to_string())
            .env_remove("APP_URL")
            .env_remove("MAIL_RENDERER_ORIGIN")
            .env_remove("MAIL_STATIC_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take();
        let output = child.stderr.take().unwrap();
        let mut service = Self {
            child,
            input,
            shutdown_timeout: Duration::from_secs(1),
            _lock: lock,
        };
        let (ready, listener) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut ready = Some(ready);
            for line in BufReader::new(output)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if let Some(port) = ready_port(&line)
                    && let Some(sender) = ready.take()
                {
                    let _ = sender.send(port);
                }
            }
        });
        let actual_port = listener.recv_timeout(Duration::from_secs(15)).map_err(|_| {
            "The bundled mail service could not start. Check whether another Emc² app is using port 32145."
        })?;
        if port != 0 && port != actual_port {
            return Err("The mail service did not bind the expected loopback port.".into());
        }
        if !smoke {
            service.input.as_mut().unwrap().write_all(b"1")?;
        }
        let api = MailApi::connect(actual_port, token)?;
        service.shutdown_timeout = Duration::from_secs(32);
        Ok((service, api))
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        drop(self.input.take());
        let deadline = Instant::now() + self.shutdown_timeout;
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn random_key() -> Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *key).map_err(|_| "Could not generate a secure mail key.")?;
    Ok(key)
}

fn profile_key(profile: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let account = profile.to_str().ok_or("Expected a UTF-8 profile path.")?;
    match find_generic_password(None, KEYCHAIN_SERVICE, account) {
        Ok((key, _)) => {
            let mut result = Zeroizing::new([0; 32]);
            if key.len() != result.len() {
                return Err("The Keychain mail key is invalid.".into());
            }
            result.copy_from_slice(&key);
            Ok(result)
        }
        Err(error) if error.code() == errSecItemNotFound => {
            match profile.join("mail.sqlite").symlink_metadata() {
                Ok(_) => {
                    return Err("The Keychain key for this existing profile is missing.".into());
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            let key = random_key()?;
            SecKeychain::default()?.add_generic_password(KEYCHAIN_SERVICE, account, &*key)?;
            Ok(key)
        }
        Err(error) => Err(error.into()),
    }
}

fn ready_port(line: &str) -> Option<u16> {
    let (_, address) = line.split_once("Server running at `http://127.0.0.1:")?;
    address
        .split_once("`.")?
        .0
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
}

pub fn launch() -> Result<Option<(Sidecar, MailApi, PathBuf)>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (profile, smoke) = match args.as_slice() {
        [] => {
            let home = env::var_os("HOME").ok_or("Could not find the macOS home directory.")?;
            (
                PathBuf::from(home).join("Library/Application Support/Emc2 GPUI"),
                false,
            )
        }
        [flag, path] if flag == OsStr::new("--profile") => (PathBuf::from(path), false),
        [flag, path] if flag == OsStr::new("--check-startup") => (PathBuf::from(path), true),
        _ => return Err("Usage: Emc2 [--profile DIR | --check-startup EMPTY_DIR]".into()),
    };
    let (sidecar, api) = Sidecar::start(&profile, smoke)?;
    if smoke {
        api.snapshot()?;
        drop(sidecar);
        println!(
            "PASS: bundled Rust mail service opened an isolated encrypted profile, answered authenticated state, and exited"
        );
        return Ok(None);
    }
    Ok(Some((sidecar, api, profile.join("images"))))
}

#[cfg(test)]
mod tests {
    use super::ready_port;

    #[test]
    fn readiness_requires_a_bound_ipv4_loopback_port() {
        assert_eq!(
            ready_port("  Server running at `http://127.0.0.1:43210`. Press Ctrl+C to stop."),
            Some(43210)
        );
        assert_eq!(ready_port("Server running at `http://127.0.0.1:0`."), None);
        assert_eq!(
            ready_port("Server running at `http://0.0.0.0:43210`."),
            None
        );
        assert_eq!(ready_port("Server not running"), None);
    }
}
