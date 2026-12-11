#![cfg(all(windows, feature = "native-window"))]

use emc2_gpui_prototype::tray_lifecycle::{Action, Event, Tray};

#[test]
fn rust_tray_lifecycle_opens_hides_reopens_and_drains_cleanly() {
    let mut tray = Tray::OpenWhenReady;
    assert_eq!(tray.handle(Event::ServiceReady), Some(Action::Authorize));
    assert_eq!(tray.handle(Event::Authorized), Some(Action::Launch));
    assert_eq!(tray.handle(Event::Open), Some(Action::Focus));
    assert_eq!(tray.handle(Event::WindowClosed), Some(Action::Revoke));
    assert_eq!(tray.handle(Event::Open), Some(Action::Authorize));
    assert_eq!(tray.handle(Event::Authorized), Some(Action::Launch));
    assert_eq!(tray.handle(Event::Quit), Some(Action::RequestClose));
    assert_eq!(tray.handle(Event::WindowClosed), Some(Action::Drain));
    assert_eq!(tray.handle(Event::Open), None);
}
