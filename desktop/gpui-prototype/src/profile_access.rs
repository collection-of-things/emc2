//! Read-only access to an existing Windows Electron profile.

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, Tag, aead::AeadInPlace};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    process::Child,
    ptr, slice,
};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_SHARING_VIOLATION, LocalFree},
    Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
        CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    },
    System::Threading::GetCurrentProcess,
};
use zeroize::{Zeroize, Zeroizing};

pub use crate::profile_key::InstallKey;
use crate::profile_key::{BASE64_KEY_BYTES, KEY_BYTES};
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;

#[derive(Debug)]
pub enum ProfileError {
    InUse,
    LockIo(io::Error),
    LocalStateIo(io::Error),
    InvalidLocalState,
    UnprotectFailed(io::Error),
    ProtectedKeyIo(io::Error),
    InvalidProtectedKey,
    AuthenticationFailed,
    InvalidInstallKey,
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InUse => f.write_str("The desktop profile is already in use."),
            Self::LockIo(error) => write!(f, "Could not lock the desktop profile: {error}"),
            Self::LocalStateIo(error) => write!(f, "Could not read Local State: {error}"),
            Self::InvalidLocalState => {
                f.write_str("Local State has no valid Windows wrapping key.")
            }
            Self::UnprotectFailed(error) => {
                write!(
                    f,
                    "Windows could not unwrap the profile key for this user: {error}"
                )
            }
            Self::ProtectedKeyIo(error) => write!(f, "Could not read mail/key.protected: {error}"),
            Self::InvalidProtectedKey => {
                f.write_str("mail/key.protected is not a supported v10 envelope.")
            }
            Self::AuthenticationFailed => {
                f.write_str("mail/key.protected could not be authenticated.")
            }
            Self::InvalidInstallKey => f.write_str("The protected mail install key is invalid."),
        }
    }
}

impl std::error::Error for ProfileError {}

/// Hold this guard until the Node service has exited and released the profile.
pub struct ProfileLock {
    profile: PathBuf,
    _lock: File,
}

impl ProfileLock {
    pub fn keep_locked_in(&self, owner: &Child) -> io::Result<()> {
        let mut held = ptr::null_mut();
        // The duplicate stays open in the service until it exits, even if its launcher dies.
        let result = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                self._lock.as_raw_handle(),
                owner.as_raw_handle(),
                &mut held,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// Locks an existing Electron user-data directory, without creating a profile.
    pub fn acquire(profile: &Path) -> Result<Self, ProfileError> {
        let profile = fs::canonicalize(profile).map_err(ProfileError::LockIo)?;
        // The Chromium Windows singleton holds a writer that shares only reads;
        // refusing another writer is the interlock in both directions.
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(profile.join("lockfile"))
            .map_err(|error| {
                if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
                    ProfileError::InUse
                } else {
                    ProfileError::LockIo(error)
                }
            })?;
        Ok(Self {
            profile,
            _lock: lock,
        })
    }

    pub fn resolve_install_key(&self) -> Result<InstallKey, ProfileError> {
        let envelope = fs::read(self.profile.join("mail/key.protected"))
            .map_err(ProfileError::ProtectedKeyIo)?;
        let state =
            fs::read(self.profile.join("Local State")).map_err(ProfileError::LocalStateIo)?;
        let blob = wrapping_blob(&state)?;
        decrypt_envelope(unprotect(&blob)?.as_bytes(), &envelope)
    }

    /// Reads the existing DPAPI-protected install key, or creates one only when neither
    /// `mail/key.protected` nor `mail/mail.sqlite` exists yet. If an earlier first launch
    /// already wrote a valid `Local State`, its wrapping key is reused; unreadable files
    /// always fail closed and are never overwritten.
    pub fn resolve_or_create_install_key(&self) -> Result<InstallKey, ProfileError> {
        let protected = self.profile.join("mail/key.protected");
        let state_path = self.profile.join("Local State");
        let database = self.profile.join("mail/mail.sqlite");
        let exists = |path: &Path| match fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        };
        let has_protected = exists(&protected).map_err(ProfileError::ProtectedKeyIo)?;
        let has_database = exists(&database).map_err(ProfileError::ProtectedKeyIo)?;
        if has_protected || has_database {
            return self.resolve_install_key();
        }

        let has_state = exists(&state_path).map_err(ProfileError::LocalStateIo)?;
        let (wrapping_key, pending_state) = if has_state {
            let state = fs::read(&state_path).map_err(ProfileError::LocalStateIo)?;
            let blob = wrapping_blob(&state)?;
            let unwrapped = unprotect(&blob)?;
            let mut key = Zeroizing::new([0u8; KEY_BYTES]);
            key.copy_from_slice(unwrapped.as_bytes());
            (key, None)
        } else {
            let key = random_bytes::<KEY_BYTES>().map_err(ProfileError::LocalStateIo)?;
            let protected_wrapping = protect(&*key)?;
            let mut dpapi_blob = Vec::with_capacity(5 + protected_wrapping.as_bytes().len());
            dpapi_blob.extend_from_slice(b"DPAPI");
            dpapi_blob.extend_from_slice(protected_wrapping.as_bytes());
            let state_json = serde_json::to_vec(&LocalState {
                os_crypt: OsCrypt {
                    encrypted_key: STANDARD.encode(&dpapi_blob),
                },
            })
            .map_err(|_| ProfileError::InvalidLocalState)?;
            (key, Some(state_json))
        };

        let raw_install = random_bytes::<KEY_BYTES>().map_err(ProfileError::ProtectedKeyIo)?;
        let encoded_install = Zeroizing::new(STANDARD.encode(&*raw_install));
        let encoded_bytes: &[u8; BASE64_KEY_BYTES] = encoded_install
            .as_bytes()
            .try_into()
            .map_err(|_| ProfileError::InvalidInstallKey)?;
        let install_key =
            InstallKey::from_plaintext(encoded_bytes).ok_or(ProfileError::InvalidInstallKey)?;
        let nonce_bytes = random_bytes::<NONCE_BYTES>().map_err(ProfileError::ProtectedKeyIo)?;
        let cipher = Aes256Gcm::new_from_slice(&*wrapping_key)
            .map_err(|_| ProfileError::InvalidLocalState)?;
        let mut ciphertext = Zeroizing::new([0u8; BASE64_KEY_BYTES]);
        ciphertext.copy_from_slice(encoded_install.as_bytes());
        let tag = cipher
            .encrypt_in_place_detached(Nonce::from_slice(&*nonce_bytes), b"", &mut *ciphertext)
            .map_err(|_| ProfileError::AuthenticationFailed)?;
        let mut envelope = Vec::with_capacity(3 + NONCE_BYTES + BASE64_KEY_BYTES + TAG_BYTES);
        envelope.extend_from_slice(b"v10");
        envelope.extend_from_slice(&*nonce_bytes);
        envelope.extend_from_slice(&*ciphertext);
        envelope.extend_from_slice(tag.as_slice());

        if let Some(state_json) = pending_state {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&state_path)
                .and_then(|mut file| {
                    file.write_all(&state_json)?;
                    file.sync_all()
                })
                .map_err(ProfileError::LocalStateIo)?;
        }
        fs::create_dir_all(self.profile.join("mail")).map_err(ProfileError::ProtectedKeyIo)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&protected)
            .and_then(|mut file| {
                file.write_all(&envelope)?;
                file.sync_all()
            })
            .map_err(ProfileError::ProtectedKeyIo)?;
        Ok(install_key)
    }
}

#[derive(Deserialize, Serialize)]
struct LocalState {
    os_crypt: OsCrypt,
}

#[derive(Deserialize, Serialize)]
struct OsCrypt {
    encrypted_key: String,
}

fn wrapping_blob(state: &[u8]) -> Result<Vec<u8>, ProfileError> {
    let state: LocalState =
        serde_json::from_slice(state).map_err(|_| ProfileError::InvalidLocalState)?;
    let blob = STANDARD
        .decode(state.os_crypt.encrypted_key)
        .map_err(|_| ProfileError::InvalidLocalState)?;
    blob.strip_prefix(b"DPAPI")
        .filter(|payload| !payload.is_empty())
        .map(<[u8]>::to_vec)
        .ok_or(ProfileError::InvalidLocalState)
}

struct Unprotected(CRYPT_INTEGER_BLOB);

impl Unprotected {
    fn as_bytes(&self) -> &[u8] {
        if self.0.pbData.is_null() {
            return &[];
        }
        // SAFETY: DPAPI owns the allocation until this guard frees it.
        unsafe { slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for Unprotected {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // SAFETY: This guard owns the DPAPI allocation and is its sole writer.
            unsafe {
                slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize).zeroize();
                LocalFree(self.0.pbData.cast());
            }
        }
    }
}

fn random_bytes<const N: usize>() -> io::Result<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0u8; N]);
    // SAFETY: BCryptGenRandom writes N bytes into the mutable buffer.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            N as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(
            "Windows could not generate a cryptographic key.",
        ));
    }
    Ok(bytes)
}

fn protect(payload: &[u8]) -> Result<Unprotected, ProfileError> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: payload
            .len()
            .try_into()
            .map_err(|_| ProfileError::InvalidLocalState)?,
        pbData: payload.as_ptr().cast_mut(),
    };
    let mut output = Unprotected(CRYPT_INTEGER_BLOB::default());
    // SAFETY: CryptProtectData reads input without retaining it and allocates output with LocalAlloc.
    let success = unsafe {
        CryptProtectData(
            &input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    };
    if success == 0 {
        return Err(ProfileError::UnprotectFailed(io::Error::last_os_error()));
    }
    Ok(output)
}

fn unprotect(payload: &[u8]) -> Result<Unprotected, ProfileError> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: payload
            .len()
            .try_into()
            .map_err(|_| ProfileError::InvalidLocalState)?,
        pbData: payload.as_ptr().cast_mut(),
    };
    let mut output = Unprotected(CRYPT_INTEGER_BLOB::default());
    // SAFETY: CryptUnprotectData reads input without retaining it and allocates output with LocalAlloc.
    let success = unsafe {
        CryptUnprotectData(
            &input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    };
    if success == 0 {
        return Err(ProfileError::UnprotectFailed(io::Error::last_os_error()));
    }
    if output.as_bytes().len() != KEY_BYTES {
        return Err(ProfileError::InvalidLocalState);
    }
    Ok(output)
}

fn decrypt_envelope(key: &[u8], envelope: &[u8]) -> Result<InstallKey, ProfileError> {
    let body = envelope
        .strip_prefix(b"v10")
        .filter(|body| body.len() == NONCE_BYTES + BASE64_KEY_BYTES + TAG_BYTES)
        .ok_or(ProfileError::InvalidProtectedKey)?;
    let (nonce, ciphertext) = body.split_at(NONCE_BYTES);
    let (ciphertext, tag) = ciphertext.split_at(BASE64_KEY_BYTES);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ProfileError::InvalidLocalState)?;
    let mut plaintext = Zeroizing::new([0; BASE64_KEY_BYTES]);
    plaintext.copy_from_slice(ciphertext);
    cipher
        .decrypt_in_place_detached(
            Nonce::from_slice(nonce),
            b"",
            &mut *plaintext,
            Tag::from_slice(tag),
        )
        .map_err(|_| ProfileError::AuthenticationFailed)?;
    InstallKey::from_plaintext(&plaintext).ok_or(ProfileError::InvalidInstallKey)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use windows_sys::Win32::Security::Cryptography::CryptProtectData;

    fn protect_for_current_user(key: &[u8]) -> Vec<u8> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: key.len().try_into().unwrap(),
            pbData: key.as_ptr().cast_mut(),
        };
        let mut output = Unprotected(CRYPT_INTEGER_BLOB::default());
        // SAFETY: The input remains valid for the call; the resulting allocation belongs to output.
        let success = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        };
        assert_ne!(success, 0, "DPAPI: {}", io::Error::last_os_error());
        output.as_bytes().to_vec()
    }

    fn local_state(blob: &[u8]) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "os_crypt": { "encrypted_key": STANDARD.encode([b"DPAPI", blob].concat()) }
        }))
        .unwrap()
    }

    fn seal(key: &[u8; KEY_BYTES], plaintext: &[u8]) -> Vec<u8> {
        let nonce = [3; NONCE_BYTES];
        let cipher = Aes256Gcm::new(key.into());
        let mut ciphertext = plaintext.to_vec();
        let tag = cipher
            .encrypt_in_place_detached((&nonce).into(), b"", &mut ciphertext)
            .unwrap();
        [b"v10".as_slice(), &nonce, &ciphertext, &tag].concat()
    }

    #[test]
    fn resolves_only_authenticated_canonical_install_keys() {
        let profile = TempDir::new().unwrap();
        let state_path = profile.path().join("Local State");
        let mail = profile.path().join("mail");
        fs::create_dir(&mail).unwrap();
        let protected_path = mail.join("key.protected");
        let settings = profile.path().join("settings.env");
        fs::write(&settings, b"# synthetic settings").unwrap();
        let lock = ProfileLock::acquire(profile.path()).unwrap();
        assert!(matches!(
            lock.resolve_install_key(),
            Err(ProfileError::ProtectedKeyIo(error)) if error.kind() == io::ErrorKind::NotFound
        ));
        assert!(!protected_path.exists());

        let key = [7; KEY_BYTES];
        let expected = STANDARD.encode([11; KEY_BYTES]);
        let wrapped = seal(&key, expected.as_bytes());
        fs::write(&protected_path, &wrapped).unwrap();
        assert!(matches!(
            lock.resolve_install_key(),
            Err(ProfileError::LocalStateIo(error)) if error.kind() == io::ErrorKind::NotFound
        ));
        assert!(!state_path.exists());

        let state = local_state(&protect_for_current_user(&key));
        fs::write(&state_path, &state).unwrap();
        assert!(lock.resolve_install_key().unwrap().as_str() == expected);
        assert_eq!(fs::read(&protected_path).unwrap(), wrapped);
        assert_eq!(fs::read(&state_path).unwrap(), state);

        let mut tampered = wrapped.clone();
        *tampered.last_mut().unwrap() ^= 1;
        for (bytes, expected_error) in [
            (&b"v10"[..], ProfileError::InvalidProtectedKey),
            (&tampered, ProfileError::AuthenticationFailed),
            (
                &seal(&key, &[b'!'; BASE64_KEY_BYTES]),
                ProfileError::InvalidInstallKey,
            ),
        ] {
            fs::write(&protected_path, bytes).unwrap();
            assert!(lock.resolve_install_key().is_err_and(|error| {
                std::mem::discriminant(&error) == std::mem::discriminant(&expected_error)
            }));
            assert_eq!(fs::read(&protected_path).unwrap(), bytes);
        }
        fs::write(&protected_path, &wrapped).unwrap();

        let invalid_dpapi = local_state(b"invalid DPAPI payload");
        fs::write(&state_path, &invalid_dpapi).unwrap();
        assert!(matches!(
            lock.resolve_install_key(),
            Err(ProfileError::UnprotectFailed(_))
        ));
        assert_eq!(fs::read(&state_path).unwrap(), invalid_dpapi);
        assert_eq!(fs::read(&protected_path).unwrap(), wrapped);
        assert_eq!(fs::read(&settings).unwrap(), b"# synthetic settings");
    }

    #[test]
    fn rejects_invalid_local_state() {
        for invalid in [
            &b"not JSON"[..],
            br#"{"os_crypt":{}}"#,
            br#"{"os_crypt":{"encrypted_key":"bad!"}}"#,
            br#"{"os_crypt":{"encrypted_key":"d3Jvbmc="}}"#,
            br#"{"os_crypt":{"encrypted_key":"RFBBUEk="}}"#,
        ] {
            assert!(matches!(
                wrapping_blob(invalid),
                Err(ProfileError::InvalidLocalState)
            ));
        }
    }

    #[test]
    fn exclusive_lock_releases_and_does_not_create_profiles() {
        let profile = TempDir::new().unwrap();
        let lockfile = profile.path().join("lockfile");
        fs::write(&lockfile, b"").unwrap();
        let lock = ProfileLock::acquire(profile.path()).unwrap();
        assert!(matches!(
            ProfileLock::acquire(profile.path()),
            Err(ProfileError::InUse)
        ));
        drop(lock);
        assert!(!lockfile.exists());
        assert!(ProfileLock::acquire(profile.path()).is_ok());
        let missing = profile.path().join("missing");
        assert!(matches!(
            ProfileLock::acquire(&missing),
            Err(ProfileError::LockIo(error)) if error.kind() == io::ErrorKind::NotFound
        ));
        assert!(!missing.exists());
    }
}
