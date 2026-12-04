#![cfg(windows)]

use emc2_gpui_prototype::profile_access::{ProfileError, ProfileLock};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, MutexGuard},
};

// Both acceptance cases launch Electron's production startup check on port 32145.
fn acceptance_run() -> MutexGuard<'static, ()> {
    static ACCEPTANCE: Mutex<()> = Mutex::new(());
    ACCEPTANCE.lock().unwrap_or_else(|error| error.into_inner())
}

fn command(program: impl AsRef<std::ffi::OsStr>, repo: &Path) -> Command {
    let mut child = Command::new(program);
    child.current_dir(repo);
    for (name, _) in env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if ["MAIL_", "EMC2_", "GOOGLE_", "TYPESAFE_", "JEV_"]
            .iter()
            .any(|prefix| upper.starts_with(prefix))
            || matches!(
                upper.as_str(),
                "ELECTRON_RUN_AS_NODE" | "NODE_OPTIONS" | "APP_URL"
            )
        {
            child.env_remove(name);
        }
    }
    child
}

fn profile_arg(profile: &Path) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from("--user-data-dir=");
    arg.push(profile);
    arg
}

fn startup(repo: &Path, fixture: &Path, profile: &Path, expected: &str) {
    let output = command("node.exe", repo)
        .env("APPDATA", profile.parent().unwrap())
        .arg(fixture)
        .args(["startup", expected])
        .arg(profile_arg(profile))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Electron startup check ({expected}): {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn marker(stdout: impl io::Read, prefix: &str) -> Option<String> {
    BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .find_map(|line| line.strip_prefix(prefix).map(str::to_owned))
}

fn checksums(profile: &Path) -> Vec<Option<[u8; 32]>> {
    [
        "mail/key.protected",
        "Local State",
        "settings.env",
        "mail/mail.sqlite",
        "mail/key",
    ]
    .iter()
    .map(|name| match fs::read(profile.join(name)) {
        Ok(bytes) => Some(Sha256::digest(bytes).into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => panic!("Cannot read synthetic {name}: {error}"),
    })
    .collect()
}

#[test]
#[ignore = "requires npm ci, npm run build, and a Windows desktop session"]
fn electron_profile_round_trip() {
    let _run = acceptance_run();
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = crate_dir.join("../..");
    let fixture = crate_dir.join("tests/profile_access_fixture.cjs");
    let appdata = tempfile::tempdir().unwrap();
    let path = &appdata.path().join("Emc²");
    fs::create_dir(path).unwrap();
    startup(&repo, &fixture, path, "opened");
    println!("Electron created and opened the isolated encrypted profile.");

    let mut electron = command(repo.join("node_modules/electron/dist/electron.exe"), &repo)
        .env("APPDATA", appdata.path())
        .arg(&fixture)
        .arg(profile_arg(path))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let expected_digest = marker(electron.stdout.take().unwrap(), "PROFILE_LOCKED ");
    let exclusion = expected_digest.as_ref().map(|_| ProfileLock::acquire(path));
    drop(electron.stdin.take());
    assert!(
        electron.wait().unwrap().success(),
        "Electron fixture did not exit cleanly"
    );
    let expected_digest = expected_digest.expect("Electron fixture not ready");
    match exclusion {
        Some(Err(ProfileError::InUse)) => {}
        Some(Err(error)) => panic!("Expected singleton lock refusal, got: {error}"),
        _ => panic!("Rust acquired the singleton lock while Electron held it"),
    }
    println!("Rust refused the profile while Electron held its singleton lock.");

    let lock = ProfileLock::acquire(path).unwrap();
    let before = checksums(path);
    assert!(matches!(
        ProfileLock::acquire(path),
        Err(ProfileError::InUse)
    ));
    startup(&repo, &fixture, path, "refused");
    assert_eq!(checksums(path), before);
    println!("Electron and a second Rust guard refused the profile while Rust held the lock.");

    let key = lock.resolve_install_key().unwrap();
    assert!(
        format!("{:x}", Sha256::digest(key.as_str())) == expected_digest,
        "Install keys differ"
    );
    assert_eq!(checksums(path), before);
    let mut node = command("node.exe", &repo)
        .args(["--import", "tsx"])
        .arg(&fixture)
        .arg("read")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    node.stdin
        .take()
        .unwrap()
        .write_all(key.as_str().as_bytes())
        .unwrap();
    drop(key);
    assert!(
        node.wait().unwrap().success(),
        "Node could not read the encrypted record"
    );
    println!("Rust resolved the same install key; the Node service read the encrypted record.");

    let state_path = path.join("Local State");
    let state = fs::read(&state_path).unwrap();
    let wrapper_path = path.join("mail/key.protected");
    let wrapper = fs::read(&wrapper_path).unwrap();
    fs::remove_file(&wrapper_path).unwrap();
    let missing = checksums(path);
    assert!(matches!(
        lock.resolve_install_key(),
        Err(ProfileError::ProtectedKeyIo(error)) if error.kind() == io::ErrorKind::NotFound
    ));
    assert_eq!(checksums(path), missing);

    let mut corrupt = wrapper.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    fs::write(&wrapper_path, corrupt).unwrap();
    let tampered = checksums(path);
    assert!(matches!(
        lock.resolve_install_key(),
        Err(ProfileError::AuthenticationFailed)
    ));
    assert_eq!(checksums(path), tampered);
    fs::write(&wrapper_path, &wrapper).unwrap();

    fs::write(
        &state_path,
        br#"{"os_crypt":{"encrypted_key":"RFBBUEludmFsaWQ="}}"#,
    )
    .unwrap();
    let bad_dpapi = checksums(path);
    assert!(matches!(
        lock.resolve_install_key(),
        Err(ProfileError::UnprotectFailed(_))
    ));
    assert_eq!(checksums(path), bad_dpapi);
    fs::write(&state_path, state).unwrap();
    drop(lock);
    println!(
        "Missing/tampered wrappers and an invalid DPAPI blob failed without changing file hashes."
    );

    startup(&repo, &fixture, path, "opened");
    println!("Electron reopened the profile after the Rust guard was released.");
}

#[cfg(feature = "native-window")]
#[test]
#[ignore = "requires npm ci, npm run build, and a Windows desktop session"]
fn opt_in_service_shares_electrons_disposable_profile() {
    let _run = acceptance_run();
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/profile_access_fixture.cjs");
    let appdata = tempfile::tempdir().unwrap();
    let profile = appdata.path().join("Emc²");
    fs::create_dir(&profile).unwrap();
    startup(&repo, &fixture, &profile, "opened");
    let mut electron = command(repo.join("node_modules/electron/dist/electron.exe"), &repo)
        .env("APPDATA", appdata.path())
        .arg(&fixture)
        .arg(profile_arg(&profile))
        .arg("--seed-preview-account")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ready = marker(electron.stdout.take().unwrap(), "PROFILE_LOCKED ");
    if ready.is_none() {
        drop(electron.stdin.take());
        panic!(
            "Electron fixture not ready (exit: {})",
            electron.wait().unwrap()
        );
    }
    let broker = env!("CARGO_BIN_EXE_emc2-gpui-prototype");
    let response = command("node.exe", &repo)
        .env("APPDATA", appdata.path())
        .arg(&fixture)
        .args(["launch-preview-busy", broker])
        .output()
        .unwrap();
    drop(electron.stdin.take());
    assert!(electron.wait().unwrap().success());
    assert!(
        response.status.success(),
        "GPUI did not report Electron's profile as locked: {}",
        String::from_utf8_lossy(&response.stderr)
    );

    fs::write(
        profile.join("settings.env"),
        "# Preserve this file\nGOOGLE_CLIENT_ID=synthetic-legacy\n",
    )
    .unwrap();
    let before = checksums(&profile);
    assert!(before[..4].iter().all(Option::is_some));
    let mut preview = command("node.exe", &repo)
        .env("APPDATA", appdata.path())
        .arg(&fixture)
        .args(["launch-preview", broker])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ready = marker(preview.stdout.take().unwrap(), "PREVIEW_DRAFT_SAVED");
    if ready.as_deref() != Some("") {
        drop(preview.stdin.take());
        panic!(
            "GPUI fixture did not save the draft (exit: {})",
            preview.wait().unwrap()
        );
    }
    let locked = matches!(ProfileLock::acquire(&profile), Err(ProfileError::InUse));
    startup(&repo, &fixture, &profile, "refused");
    drop(preview.stdin.take());
    assert!(preview.wait().unwrap().success());
    assert!(locked);
    assert_eq!(checksums(&profile)[..3], before[..3]);
    println!(
        "Both launches enforced the singleton, and settings and key files stayed byte-identical."
    );

    let verified = command(repo.join("node_modules/electron/dist/electron.exe"), &repo)
        .env("APPDATA", appdata.path())
        .arg(&fixture)
        .arg(profile_arg(&profile))
        .arg("--verify-preview-draft")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "Electron could not read the preview draft"
    );
    assert!(String::from_utf8_lossy(&verified.stdout).contains("PROFILE_DRAFT_VERIFIED"));
    println!("Electron reopened the isolated store and read the preview's saved draft.");
}
