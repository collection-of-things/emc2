use base64::{Engine, engine::general_purpose::STANDARD};
use emc2_gpui_prototype::mail::{MailApi, Result};
use secret_service::{EncryptionType, blocking::SecretService};
use std::{
    collections::HashMap,
    env,
    fs::{self, DirBuilder, File},
    io::{self, BufRead, BufReader, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
use zeroize::Zeroizing;

const PORT: u16 = 32145;
const FALLBACK: &str = "Mail encryption key is protected only by file permissions. Set up GNOME Keyring or KWallet for system encryption on new profiles.";

pub struct Desktop {
    pub api: MailApi,
    pub preference: PathBuf,
    pub warning: Option<&'static str>,
    pub check: bool,
    _service: Service,
    _lock: File,
}

struct Service {
    child: Child,
    input: Option<ChildStdin>,
    online_reporter: Option<(mpsc::Sender<()>, thread::JoinHandle<()>)>,
}

impl Service {
    fn report_online(&mut self) -> io::Result<()> {
        let mut input = self.input.take().expect("piped service stdin");
        let mut previous = is_online();
        input.write_all(if previous { b"1" } else { b"0" })?;
        let (stop, stopped) = mpsc::channel();
        let reporter = thread::spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                stopped.recv_timeout(Duration::from_millis(250))
            {
                let current = is_online();
                if current != previous {
                    if input.write_all(if current { b"1" } else { b"0" }).is_err() {
                        break;
                    }
                    previous = current;
                }
            }
        });
        self.online_reporter = Some((stop, reporter));
        Ok(())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some((stop, reporter)) = self.online_reporter.take() {
            drop(stop);
            let _ = reporter.join();
        }
        drop(self.input.take());
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Desktop {
    pub fn start() -> Result<Self> {
        let mut profile = None;
        let mut check = false;
        let mut args = env::args_os().skip(1);
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--check-startup") => check = true,
                Some("--user-data-dir") => {
                    profile = Some(PathBuf::from(
                        args.next().ok_or("--user-data-dir needs a path")?,
                    ));
                }
                Some(arg) if arg.starts_with("--user-data-dir=") => {
                    profile = Some(PathBuf::from(&arg["--user-data-dir=".len()..]));
                }
                _ => {
                    return Err(
                        "Usage: emc2-gpui-prototype [--user-data-dir PATH] [--check-startup]"
                            .into(),
                    );
                }
            }
        }
        if profile
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            return Err("--user-data-dir needs a path.".into());
        }
        if check && profile.is_none() {
            return Err("--check-startup requires an explicit disposable --user-data-dir.".into());
        }
        let profile = match profile {
            Some(profile) => profile,
            None => env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| {
                    env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
                })
                .ok_or("Set HOME or XDG_DATA_HOME to use the Emc² desktop app.")?
                .join("emc2-gpui"),
        };
        let mail = profile.join("mail");
        if check && exists(&mail.join("mail.sqlite"))? {
            return Err("--check-startup requires a fresh mail profile.".into());
        }
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&mail)?;
        let profile = profile.canonicalize()?;
        let mail = profile.join("mail");
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(profile.join("desktop.lock"))?;
        lock.try_lock().map_err(|error| {
            format!("Could not lock the Emc² profile. Is it already open? {error}")
        })?;
        let (key, fallback) = profile_key(&mail)?;
        if fallback {
            eprintln!("{FALLBACK}");
        }

        let binary = env::current_exe()?.with_file_name("emc2-mail-service");
        let token = hex_random::<32>()?;
        let origin = format!("http://127.0.0.1:{PORT}");
        let mut command = Command::new(binary);
        for (name, _) in env::vars_os() {
            if name.to_string_lossy().starts_with("MAIL_") {
                command.env_remove(name);
            }
        }
        let child = command
            .current_dir(&profile)
            .env("MAIL_DATA_DIR", &mail)
            .env("MAIL_DATA_KEY", key.as_str())
            .env("MAIL_DESKTOP_TOKEN", &token)
            .env("MAIL_DESKTOP_SIDECAR", "1")
            .env("APP_URL", &origin)
            .env("SERVER_PORT", PORT.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut service = Service {
            child,
            input: None,
            online_reporter: None,
        };
        service.input = service.child.stdin.take();
        let stderr = service.child.stderr.take().expect("piped service stderr");
        let banner = format!("Server running at `{origin}`. Press Ctrl+C to stop.");
        let (ready, startup) = mpsc::sync_channel(1);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(io::Result::ok) {
                if line == banner {
                    let _ = ready.try_send(());
                }
                eprintln!("{line}");
            }
        });
        startup.recv_timeout(Duration::from_secs(15))
            .map_err(|_| "The bundled mail service did not start. Close other Emc² apps and check that port 32145 is free.")?;
        if !check {
            service.report_online()?;
        }
        Ok(Self {
            api: MailApi::connect(PORT, token)?,
            preference: profile.join("reader-images"),
            warning: fallback.then_some(FALLBACK),
            check,
            _service: service,
            _lock: lock,
        })
    }
}

fn is_online() -> bool {
    fs::read_to_string("/proc/net/route").is_ok_and(|routes| has_default_route(&routes, false))
        || fs::read_to_string("/proc/net/ipv6_route")
            .is_ok_and(|routes| has_default_route(&routes, true))
}

fn has_default_route(routes: &str, ipv6: bool) -> bool {
    const UP: u32 = 0x1;
    const REJECT: u32 = 0x200;
    routes.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let (interface, destination, prefix_or_mask, flags) = if ipv6 {
            let destination = fields.next();
            let prefix = fields.next();
            let flags = fields.nth(6);
            (fields.next(), destination, prefix, flags)
        } else {
            let interface = fields.next();
            let destination = fields.next();
            let flags = fields.nth(1);
            (interface, destination, fields.nth(3), flags)
        };
        let default = if ipv6 {
            destination == Some("00000000000000000000000000000000") && prefix_or_mask == Some("00")
        } else {
            destination == Some("00000000") && prefix_or_mask == Some("00000000")
        };
        default
            && interface.is_some_and(|name| name != "lo")
            && flags
                .and_then(|flags| u32::from_str_radix(flags, 16).ok())
                .is_some_and(|flags| flags & (UP | REJECT) == UP)
    })
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "Could not generate secure random bytes.")?;
    Ok(bytes)
}

fn hex_random<const N: usize>() -> Result<String> {
    Ok(random::<N>()?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn write_private(path: &Path, value: &[u8]) -> Result<()> {
    let temporary = path.with_extension(hex_random::<16>()?);
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let result = file
        .write_all(value)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    Ok(())
}

fn validate_key(key: Zeroizing<String>) -> Result<Zeroizing<String>> {
    let decoded = Zeroizing::new(
        STANDARD
            .decode(key.as_bytes())
            .map_err(|_| "The existing mail key is invalid.")?,
    );
    if decoded.len() != 32 {
        return Err("The existing mail key is invalid.".into());
    }
    Ok(key)
}

fn profile_key(mail: &Path) -> Result<(Zeroizing<String>, bool)> {
    if exists(&mail.join("key.protected"))? {
        return Err("This is an Electron profile protected by its system keyring. Use a separate profile for GPUI; the existing mail key has not been changed.".into());
    }
    let marker = mail.join("key.secret-service");
    if exists(&marker)? {
        let id = fs::read_to_string(marker)?;
        if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("The existing mail keyring identifier is invalid.".into());
        }
        let key = load_secret(&id).map_err(
            |_| "The existing mail key could not be read. Unlock your system keyring and retry.",
        )?;
        return Ok((validate_key(key)?, false));
    }
    let local = mail.join("key.local");
    if exists(&local)? {
        let meta = fs::symlink_metadata(&local)?;
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
            return Err("The existing mail/key.local must be a private regular file.".into());
        }
        let key = validate_key(Zeroizing::new(fs::read_to_string(local)?))?;
        return Ok((key, true));
    }
    if exists(&mail.join("mail.sqlite"))? || exists(&mail.join("key"))? {
        return Err("No supported key was found for this existing mail profile.".into());
    }
    let bytes = Zeroizing::new(random::<32>()?);
    let key = Zeroizing::new(STANDARD.encode(&*bytes));
    let id = hex_random::<16>()?;
    if save_secret(&id, &key).is_ok() {
        write_private(&marker, id.as_bytes())?;
        Ok((key, false))
    } else {
        write_private(&local, key.as_bytes())?;
        Ok((key, true))
    }
}

fn attributes(id: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", "emc2-gpui"), ("profile", id)])
}

fn load_secret(id: &str) -> Result<Zeroizing<String>> {
    let service = SecretService::connect(EncryptionType::Dh)?;
    let items = service.search_items(attributes(id))?;
    let [item] = items.unlocked.as_slice() else {
        return Err("No unique unlocked mail key exists.".into());
    };
    Ok(Zeroizing::new(String::from_utf8(item.get_secret()?)?))
}

fn save_secret(id: &str, key: &str) -> Result<()> {
    let service = SecretService::connect(EncryptionType::Dh)?;
    let collection = service.get_default_collection()?;
    if collection.is_locked()? {
        return Err("The default system keyring is locked.".into());
    }
    collection.create_item(
        "Emc² mail key",
        attributes(id),
        key.as_bytes(),
        false,
        "text/plain",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_requires_a_non_loopback_usable_default_route() {
        let v4 = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n\
                  lo 00000000 00000000 0001 0 0 0 00000000 0 0 0\n\
                  eth0 00000000 0100000A 0003 0 0 0 000000FF 0 0 0\n\
                  eth0 00000000 0100000A 0203 0 0 0 00000000 0 0 0\n\
                  eth0 00000000 0100000A 0002 0 0 0 00000000 0 0 0";
        assert!(!has_default_route(v4, false));
        assert!(has_default_route(
            &format!("{v4}\neth0 00000000 0100000A 0003 0 0 1 00000000 0 0 0"),
            false
        ));

        let zero = "00000000000000000000000000000000";
        let gateway = "fe800000000000000000000000000001";
        let v6 = format!(
            "{zero} 00 {zero} 00 {zero} ffffffff 00000001 00000000 00200200 lo\n\
             {zero} 01 {zero} 00 {gateway} 00000064 00000001 00000000 00000003 eth0"
        );
        assert!(!has_default_route(&v6, true));
        assert!(has_default_route(
            &format!(
                "{v6}\n{zero} 00 {zero} 00 {gateway} 00000064 00000001 00000000 00000003 eth0"
            ),
            true
        ));
        assert!(!has_default_route("", false));
        assert!(!has_default_route("malformed", true));
    }

    #[test]
    fn reuses_an_existing_private_local_key() {
        let mail = tempfile::tempdir().unwrap();
        let key = STANDARD.encode([0; 32]);
        let path = mail.path().join("key.local");
        write_private(&path, key.as_bytes()).unwrap();
        let (stored, fallback) = profile_key(mail.path()).unwrap();
        assert!(fallback);
        assert_eq!(stored.as_str(), key);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn never_bypasses_a_protected_key_or_replaces_an_existing_database_key() {
        let mail = tempfile::tempdir().unwrap();
        let path = mail.path();
        let local = path.join("key.local");
        write_private(&local, STANDARD.encode([0; 32]).as_bytes()).unwrap();
        let protected = path.join("key.protected");
        fs::write(&protected, b"synthetic protected envelope").unwrap();
        assert!(profile_key(path).is_err());
        fs::remove_file(protected).unwrap();
        fs::remove_file(&local).unwrap();
        fs::write(path.join("mail.sqlite"), b"unreadable existing database").unwrap();
        assert!(profile_key(path).is_err());
        assert!(!local.exists());
    }

    #[test]
    fn rejects_an_invalid_or_nonprivate_local_key() {
        let mail = tempfile::tempdir().unwrap();
        let path = mail.path().join("key.local");
        write_private(&path, b"invalid").unwrap();
        assert!(profile_key(mail.path()).is_err());
        fs::write(&path, STANDARD.encode([0; 32])).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(profile_key(mail.path()).is_err());
    }
}
