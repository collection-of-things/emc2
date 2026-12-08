#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod installer_paths;
#[cfg(windows)]
mod tray_windows;

fn main() {
    #[cfg(windows)]
    {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if let [flag, destination, legacy] = args.as_slice()
            && flag == "--check-install-path"
        {
            std::process::exit(
                !matches!(
                    installer_paths::overlap(destination.as_ref(), legacy.as_ref()),
                    Ok(false)
                ) as i32,
            );
        }
        if let [flag, path] = args.as_slice()
            && flag == "--set-shortcut-app-id"
        {
            std::process::exit(
                emc2_gpui_prototype::windows_app_id::set_shortcut(std::path::Path::new(path))
                    .is_err() as i32,
            );
        }
    }
    #[cfg(windows)]
    if let Err(error) = tray_windows::run() {
        tray_windows::show_error(&error.to_string());
        std::process::exit(1);
    }
    #[cfg(not(windows))]
    {
        eprintln!("The GPUI preview tray requires Windows.");
        std::process::exit(1);
    }
}
