//! Read-only access to an existing Windows Electron profile.

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, Tag, aead::AeadInPlace};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    process::Child,
    ptr, slice,
};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_SHARING_VIOLATION, LocalFree},
    Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData},
    Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    },
    System::Threading::GetCurrentProcess,
};
use zeroize::{Zeroize, Zeroizing};

const KEY_BYTES: usize = 32;
const BASE64_KEY_BYTES: usize = 44;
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

/// A base64 install key for the mail service. Never include it in logs or arguments.
pub struct InstallKey(Zeroizing<String>);

impl InstallKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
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
}

#[derive(Deserialize)]
struct LocalState {
    os_crypt: OsCrypt,
}

#[derive(Deserialize)]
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
    let mut decoded = Zeroizing::new([0; KEY_BYTES]);
    if !matches!(
        STANDARD.decode_slice(&*plaintext, &mut *decoded),
        Ok(KEY_BYTES)
    ) {
        return Err(ProfileError::InvalidInstallKey);
    }
    let text = std::str::from_utf8(&*plaintext).map_err(|_| ProfileError::InvalidInstallKey)?;
    Ok(InstallKey(Zeroizing::new(text.to_owned())))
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
