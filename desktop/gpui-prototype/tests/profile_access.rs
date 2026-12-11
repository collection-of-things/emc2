#![cfg(windows)]

use emc2_gpui_prototype::profile_access::{ProfileError, ProfileLock};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn profile_lock_enforces_single_writer_and_roundtrips_install_key() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "emc2-profile-access-{}-{stamp}",
        std::process::id()
    ));
    let profile = dir.join("Emc2");
    fs::create_dir_all(&profile).unwrap();

    let lock = ProfileLock::acquire(&profile).expect("acquire initial profile lock");
    match ProfileLock::acquire(&profile) {
        Err(ProfileError::InUse) => {}
        Err(other) => panic!("expected ProfileError::InUse while locked, got {other}"),
        Ok(_) => panic!("second lock succeeded while first lock was held"),
    }

    let first_key = lock
        .resolve_or_create_install_key()
        .expect("create DPAPI-protected install key");
    assert!(!first_key.as_str().is_empty());

    let second_key = lock
        .resolve_or_create_install_key()
        .expect("reload existing DPAPI-protected install key");
    assert_eq!(first_key.as_str(), second_key.as_str());

    drop(lock);

    let reacquired = ProfileLock::acquire(&profile).expect("reacquire lock after drop");
    let third_key = reacquired
        .resolve_install_key()
        .expect("resolve existing install key after reacquire");
    assert_eq!(first_key.as_str(), third_key.as_str());
    drop(reacquired);
    let _ = fs::remove_dir_all(&dir);
}
