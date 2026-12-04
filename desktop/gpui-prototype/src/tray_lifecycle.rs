#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tray {
    #[default]
    Starting,
    OpenWhenReady,
    Hidden,
    Authorizing,
    Visible,
    Quitting,
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    ServiceReady,
    Open,
    Authorized,
    WindowClosed,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Authorize,
    Launch,
    Focus,
    Revoke,
    Drain,
}

impl Tray {
    pub fn handle(&mut self, event: Event) -> Option<Action> {
        use Event::*;
        let (next, action) = match (*self, event) {
            (Self::Quitting, _) => return None,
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
}
