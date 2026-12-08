use crate::Inbox;
#[cfg(windows)]
use emc2_gpui_prototype::tray_lifecycle::{TRAY_CLOSE_OWNER, TRAY_CLOSE_REJECTED};
use gpui::{App, PromptButton, PromptLevel, WeakEntity, Window};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, rc::Rc};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{PostMessageW, RemovePropW},
};

#[cfg(target_os = "macos")]
gpui::actions!(emc2_macos, [Quit]);

pub fn guard(window: &mut Window, cx: &mut App, inbox: WeakEntity<Inbox>) {
    let prompting = Rc::new(Cell::new(false));
    let close = Rc::new(move |window: &mut Window, cx: &mut App| {
        if prompting.get() {
            return false;
        }
        if !inbox
            .upgrade()
            .is_some_and(|inbox| inbox.read(cx).needs_window_close_confirmation(window, cx))
        {
            finish(window, false);
            return true;
        }
        prompting.set(true);
        let answer = window.prompt(
            PromptLevel::Warning,
            "Close with unsaved changes?",
            Some("Saved drafts remain on this device. Changes not yet saved will be lost. If the send status is unknown, this message may already have been sent."),
            &[PromptButton::cancel("Keep editing"), PromptButton::new("Close anyway")],
            cx,
        );
        let prompting = prompting.clone();
        window
            .to_async(cx)
            .spawn(async move |cx| {
                let discard = matches!(answer.await, Ok(1));
                prompting.set(false);
                let _ = cx.update(|window, _| {
                    finish(window, !discard);
                    if discard {
                        window.remove_window();
                    }
                });
            })
            .detach();
        false
    });
    let titlebar_close = close.clone();
    window.on_window_should_close(cx, move |window, cx| titlebar_close(window, cx));
    #[cfg(target_os = "macos")]
    {
        let handle = window.window_handle();
        cx.bind_keys([gpui::KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(move |_: &Quit, cx| {
            let close = close.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    if close(window, cx) {
                        window.remove_window();
                    }
                });
            });
        });
        cx.set_menus(vec![gpui::Menu {
            name: "Emc²".into(),
            items: vec![gpui::MenuItem::action("Quit Emc²", Quit)],
        }]);
    }
}

#[cfg(windows)]
fn finish(window: &Window, rejected: bool) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    unsafe {
        let tray = RemovePropW(handle.hwnd.get() as HWND, TRAY_CLOSE_OWNER);
        if rejected && !tray.is_null() {
            PostMessageW(tray, TRAY_CLOSE_REJECTED, std::process::id() as usize, 0);
        }
    }
}

#[cfg(target_os = "macos")]
fn finish(_: &Window, _: bool) {}
