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
            PropertiesSystem::IPropertyStore, SetCurrentProcessExplicitAppUserModelID, ShellLink,
        },
    },
    core::{Interface, PCWSTR, PWSTR, w},
};

const APP_ID: PCWSTR = w!("dev.screen.aggregate-mail");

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
            let mut app_id = APP_ID.as_wide().to_vec();
            app_id.push(0);
            let mut value = PROPVARIANT::default();
            let inner = &mut *value.Anonymous.Anonymous;
            inner.vt = VT_LPWSTR;
            inner.Anonymous.pwszVal = PWSTR(app_id.as_mut_ptr());
            properties.SetValue(&PKEY_AppUserModel_ID, &value)?;
            link.Save(name, true)
        })();
        CoUninitialize();
        result
    }
}
