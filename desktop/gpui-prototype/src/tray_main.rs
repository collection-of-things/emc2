#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod tray_windows;

fn main() {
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
