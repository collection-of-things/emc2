use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{
    Win32::{
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, IPersistFile, STGM_READWRITE,
                StructuredStorage::PROPVARIANT,
            },
            Variant::VT_LPWSTR,
        },
        UI::Shell::{
                PropertiesSystem::IPropertyStore, SHStrDupW, SetCurrentProcessExplicitAppUserModelID,
                ShellLink,
        },
    },
    core::{Interface, PCWSTR, w},
};

pub(crate) const APP_ID: PCWSTR = w!("dev.screen.aggregate-mail");

pub fn set_process() -> windows::core::Result<()> {
    unsafe { SetCurrentProcessExplicitAppUserModelID(APP_ID) }
}

pub fn set_shortcut(path: &Path) -> windows::core::Result<()> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let name = PCWSTR(name.as_ptr());
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let link: IPersistFile = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.Load(name, STGM_READWRITE)?;
            let properties: IPropertyStore = link.cast()?;
            let app_id = SHStrDupW(APP_ID)?;
            let mut value = PROPVARIANT::default();
            let inner = &mut *value.Anonymous.Anonymous;
            inner.vt = VT_LPWSTR;
            inner.Anonymous.pwszVal = app_id;
            properties.SetValue(&PKEY_AppUserModel_ID, &value)?;
            link.Save(name, true)
        })();
        CoUninitialize();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::IShellLinkW;

    #[test]
    fn persists_app_id_on_a_shell_shortcut() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Emc².lnk");
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let name = PCWSTR(name.as_ptr());
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                let target: Vec<_> = std::env::current_exe()
                    .unwrap()
                    .as_os_str()
                    .encode_wide()
                    .chain([0])
                    .collect();
                link.SetPath(PCWSTR(target.as_ptr())).unwrap();
                let file: IPersistFile = link.cast().unwrap();
                file.Save(name, true).unwrap();
                set_shortcut(&path).unwrap();
                let file: IPersistFile =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                file.Load(name, STGM_READWRITE).unwrap();
                let store: IPropertyStore = file.cast().unwrap();
                let value = store.GetValue(&PKEY_AppUserModel_ID).unwrap();
                assert_eq!(value.vt(), VT_LPWSTR);
                assert_eq!(
                    value.Anonymous.Anonymous.Anonymous.pwszVal.as_wide(),
                    APP_ID.as_wide()
                );
            }
            CoUninitialize();
        }
    }
}
