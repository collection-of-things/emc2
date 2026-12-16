use crate::Inbox;
#[cfg(windows)]
use emc2_gpui_prototype::tray_lifecycle::{TRAY_CLOSE_OWNER, TRAY_CLOSE_REJECTED};
use gpui::{App, PromptButton, PromptLevel, WeakEntity, Window};
#[cfg(target_os = "macos")]
use objc::runtime::{Class, Object, Sel, YES, class_addMethod, sel_registerName};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(target_os = "macos")]
use std::cell::RefCell;
use std::{cell::Cell, rc::Rc};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{PostMessageW, RemovePropW},
};

#[cfg(target_os = "macos")]
gpui::actions!(emc2_macos, [CloseWindow, Quit]);

#[cfg(target_os = "macos")]
type NativeQuit = Box<dyn Fn() -> bool>;

#[cfg(target_os = "macos")]
thread_local! {
    static NATIVE_QUIT: RefCell<Option<NativeQuit>> = RefCell::new(None);
}

#[cfg(target_os = "macos")]
pub fn allow_native_quit() {
    NATIVE_QUIT.with(|handler| handler.borrow_mut().take());
}

#[cfg(target_os = "macos")]
pub fn install_native_quit_guard() {
    extern "C" fn should_terminate(_: &Object, _: Sel, _: *mut Object) -> usize {
        NATIVE_QUIT.with(|handler| match handler.borrow().as_ref() {
            Some(can_terminate) if !can_terminate() => 0, // NSTerminateCancel
            _ => 1,                                       // NSTerminateNow
        })
    }

    // GPUI 0.2.2 calls on_app_quit from applicationWillTerminate, too late to cancel.
    let delegate = Class::get("GPUIApplicationDelegate").expect("GPUI AppKit delegate");
    let installed = unsafe {
        class_addMethod(
            std::ptr::from_ref(delegate).cast_mut(),
            sel_registerName(c"applicationShouldTerminate:".as_ptr()),
            std::mem::transmute::<
                extern "C" fn(&Object, Sel, *mut Object) -> usize,
                objc::runtime::Imp,
            >(should_terminate),
            c"Q@:@".as_ptr(),
        )
    };
    assert_eq!(installed, YES, "install AppKit quit guard");
}

thread_local! {
    static PROMPTING: Cell<bool> = const { Cell::new(false) };
}

fn confirm_or_close(window: &mut Window, cx: &mut App, needs_confirmation: bool) -> bool {
    if PROMPTING.with(Cell::get) {
        return false;
    }
    if !needs_confirmation {
        finish(window, false);
        return true;
    }
    PROMPTING.with(|flag| flag.set(true));
    let answer = window.prompt(
        PromptLevel::Warning,
        "Close with unsaved changes?",
        Some("Saved drafts remain on this device. Changes not yet saved will be lost. If the send status is unknown, this message may already have been sent."),
        &[PromptButton::cancel("Keep editing"), PromptButton::new("Close anyway")],
        cx,
    );
    window
        .to_async(cx)
        .spawn(async move |cx| {
            let discard = matches!(answer.await, Ok(1));
            PROMPTING.with(|flag| flag.set(false));
            let _ = cx.update(|window, _| {
                finish(window, !discard);
                if discard {
                    window.remove_window();
                }
            });
        })
        .detach();
    false
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn request_close(window: &mut Window, cx: &mut App, needs_confirmation: bool) {
    if confirm_or_close(window, cx, needs_confirmation) {
        window.remove_window();
    }
}

pub fn guard(window: &mut Window, cx: &mut App, inbox: WeakEntity<Inbox>) {
    let needs_confirmation = move |window: &Window, cx: &App| {
        inbox
            .upgrade()
            .is_some_and(|inbox| inbox.read(cx).needs_window_close_confirmation(window, cx))
    };
    #[cfg(target_os = "macos")]
    let native_needs_confirmation = needs_confirmation.clone();
    let close = Rc::new(move |window: &mut Window, cx: &mut App| {
        confirm_or_close(window, cx, needs_confirmation(window, cx))
    });
    let titlebar_close = close.clone();
    window.on_window_should_close(cx, move |window, cx| titlebar_close(window, cx));
    #[cfg(target_os = "macos")]
    {
        let handle = window.window_handle();
        let async_cx = cx.to_async();
        let native_cx = async_cx.clone();
        let request_close = move || {
            let close = close.clone();
            let cx = async_cx.clone();
            async_cx
                .foreground_executor()
                .spawn(async move {
                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            if close(window, cx) {
                                window.remove_window();
                            }
                        });
                    });
                })
                .detach();
        };
        let native_request_close = request_close.clone();
        NATIVE_QUIT.with(|handler| {
            *handler.borrow_mut() = Some(Box::new(move || {
                let can_terminate = handle
                    .update(&mut native_cx.clone(), |_, window, cx| {
                        !PROMPTING.with(Cell::get) && !native_needs_confirmation(window, cx)
                    })
                    .unwrap_or(false);
                if !can_terminate {
                    native_request_close();
                }
                can_terminate
            }));
        });
        cx.bind_keys([
            gpui::KeyBinding::new("cmd-q", Quit, None),
            gpui::KeyBinding::new("cmd-w", CloseWindow, None),
        ]);
        let close_window = request_close.clone();
        cx.on_action(move |_: &CloseWindow, _| close_window());
        cx.on_action(move |_: &Quit, _| request_close());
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

#[cfg(not(windows))]
fn finish(_: &Window, _: bool) {}
