#[cfg(windows)]
pub const TRAY_CLOSE_OWNER: *const u16 = windows_sys::w!("Emc2.GpuiPreview.CloseOwner.v1");
#[cfg(windows)]
pub const TRAY_CLOSE_REJECTED: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tray {
    #[default]
    Starting,
    OpenWhenReady,
    Hidden,
    Authorizing,
    Visible,
    ClosingWindow,
    Quitting,
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    ServiceReady,
    Open,
    Authorized,
    WindowClosed,
    CloseRejected,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Authorize,
    Launch,
    Focus,
    Revoke,
    RequestClose,
    Drain,
}

impl Tray {
    pub fn handle(&mut self, event: Event) -> Option<Action> {
        use Event::*;
        let (next, action) = match (*self, event) {
            (Self::Quitting, _) => return None,
            (Self::Visible, Quit) => (Self::ClosingWindow, Some(Action::RequestClose)),
            (Self::ClosingWindow, WindowClosed) => (Self::Quitting, Some(Action::Drain)),
            (Self::ClosingWindow, CloseRejected) => (Self::Visible, None),
            (Self::ClosingWindow, Open) => (Self::ClosingWindow, Some(Action::Focus)),
            (Self::ClosingWindow, _) => return None,
            (_, Quit) => (Self::Quitting, Some(Action::Drain)),
            (Self::Starting, Open) => (Self::OpenWhenReady, None),
            (Self::Starting, ServiceReady) => (Self::Hidden, None),
            (Self::OpenWhenReady, ServiceReady) | (Self::Hidden, Open) => {
                (Self::Authorizing, Some(Action::Authorize))
            }
            (Self::Authorizing, Authorized) => (Self::Visible, Some(Action::Launch)),
            (Self::Visible, Open) => (Self::Visible, Some(Action::Focus)),
            (Self::Visible, WindowClosed) => (Self::Hidden, Some(Action::Revoke)),
            _ => return None,
        };
        *self = next;
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_reopen_and_focus_only_one_frontend() {
        let mut tray = Tray::default();
        assert_eq!(tray.handle(Event::ServiceReady), None);
        assert_eq!(tray, Tray::Hidden);
        assert_eq!(tray.handle(Event::Open), Some(Action::Authorize));
        assert_eq!(tray.handle(Event::Open), None);
        assert_eq!(tray.handle(Event::Authorized), Some(Action::Launch));
        assert_eq!(tray.handle(Event::Open), Some(Action::Focus));
        assert_eq!(tray.handle(Event::WindowClosed), Some(Action::Revoke));
        assert_eq!(tray.handle(Event::Open), Some(Action::Authorize));
    }

    #[test]
    fn early_open_waits_and_quit_cannot_reopen() {
        let mut tray = Tray::default();
        assert_eq!(tray.handle(Event::Open), None);
        assert_eq!(tray.handle(Event::ServiceReady), Some(Action::Authorize));
        assert_eq!(tray.handle(Event::Quit), Some(Action::Drain));
        assert_eq!(tray.handle(Event::Authorized), None);
        assert_eq!(tray.handle(Event::Open), None);
        assert_eq!(tray.handle(Event::Quit), None);
        assert_eq!(tray, Tray::Quitting);
    }

    #[test]
    fn quit_waits_for_window_close_and_keep_editing_cancels_quit() {
        let mut tray = Tray::Visible;
        assert_eq!(tray.handle(Event::Quit), Some(Action::RequestClose));
        assert_eq!(tray.handle(Event::Quit), None);
        assert_eq!(tray.handle(Event::CloseRejected), None);
        assert_eq!(tray, Tray::Visible);
        assert_eq!(tray.handle(Event::WindowClosed), Some(Action::Revoke));
        assert_eq!(tray.handle(Event::Open), Some(Action::Authorize));
        assert_eq!(tray.handle(Event::Authorized), Some(Action::Launch));
        assert_eq!(tray.handle(Event::Quit), Some(Action::RequestClose));
        assert_eq!(tray.handle(Event::WindowClosed), Some(Action::Drain));
        assert_eq!(tray, Tray::Quitting);
    }
}
