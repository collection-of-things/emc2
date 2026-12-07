use crate::Inbox;
use emc2_gpui_prototype::tray_lifecycle::{TRAY_CLOSE_OWNER, TRAY_CLOSE_REJECTED};
use gpui::{App, PromptButton, PromptLevel, WeakEntity, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, rc::Rc};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{PostMessageW, RemovePropW},
};

pub fn guard(window: &mut Window, cx: &App, inbox: WeakEntity<Inbox>) {
    let prompting = Rc::new(Cell::new(false));
    window.on_window_should_close(cx, move |window, cx| {
        if prompting.get() {
            return false;
        }
        if !inbox.upgrade().is_some_and(|inbox| {
            inbox.read(cx).needs_window_close_confirmation(window, cx)
        }) {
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
        window.to_async(cx).spawn(async move |cx| {
            let discard = matches!(answer.await, Ok(1));
            prompting.set(false);
            let _ = cx.update(|window, _| {
                finish(window, !discard);
                if discard {
                    window.remove_window();
                }
            });
        }).detach();
        false
    });
}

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
