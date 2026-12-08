use std::{
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

fn canonical_install_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut existing = absolute.as_path();
    loop {
        match fs::canonicalize(existing) {
            Ok(resolved) => {
                let suffix = absolute.strip_prefix(existing).unwrap();
                return Ok(if suffix.as_os_str().is_empty() {
                    resolved
                } else {
                    resolved.join(suffix)
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match fs::symlink_metadata(existing) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                    Ok(_) => return Err(error),
                }
                existing = existing.parent().ok_or(error)?;
            }
            Err(error) => return Err(error),
        }
    }
}

fn is_within(path: &Path, parent: &Path) -> bool {
    let parent = parent.as_os_str().encode_wide().collect::<Vec<_>>();
    path.ancestors().any(|ancestor| {
        let ancestor = ancestor.as_os_str().encode_wide().collect::<Vec<_>>();
        unsafe {
            CompareStringOrdinal(
                ancestor.as_ptr(),
                ancestor.len() as i32,
                parent.as_ptr(),
                parent.len() as i32,
                1,
            ) == CSTR_EQUAL
        }
    })
}

pub fn overlap(destination: &Path, legacy: &Path) -> io::Result<bool> {
    let destination = canonical_install_path(destination)?;
    let legacy = canonical_install_path(legacy)?;
    Ok(is_within(&destination, &legacy) || is_within(&legacy, &destination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_legacy_dir_ancestors_and_descendants_but_not_siblings() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("Emc2");
        fs::create_dir(&legacy).unwrap();
        for destination in [
            legacy.clone(),
            root.path().join("EMC2"),
            legacy.join("new").join("not-yet-created"),
            legacy.join("..").join("Emc2"),
            root.path().to_path_buf(),
        ] {
            assert!(overlap(&destination, &legacy).unwrap(), "{destination:?}");
        }
        assert!(!overlap(&root.path().join("Emc2-GPUI"), &legacy).unwrap());
    }
}
