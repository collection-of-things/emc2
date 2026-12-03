#[derive(Clone, Copy)]
#[repr(usize)]
enum BlurGuard {
    PendingCancel,
    Cancelling,
    AwaitingStart,
}

#[derive(Clone, Copy)]
enum Message {
    Cancel,
    KeyDown,
    Start,
    Composition,
    Other,
}

#[derive(PartialEq, Eq, Debug)]
enum Dispatch {
    Cancel,
    CancelThenForward,
    Drop,
    Forward,
    ForwardAndRelease,
}

impl BlurGuard {
    fn dispatch(self, message: Message) -> Dispatch {
        match (self, message) {
            (Self::PendingCancel, Message::Cancel) => Dispatch::Cancel,
            (Self::PendingCancel, Message::KeyDown) => Dispatch::CancelThenForward,
            (_, Message::Cancel | Message::Composition) => Dispatch::Drop,
            (Self::AwaitingStart, Message::Start) => Dispatch::ForwardAndRelease,
            (_, Message::Start) => Dispatch::Drop,
            _ => Dispatch::Forward,
        }
    }
}

#[cfg(windows)]
mod native {
    use super::{BlurGuard, Dispatch, Message};
    use raw_window_handle::{RawWindowHandle, WindowHandle};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Input::Ime::{
                CPS_CANCEL, ImmGetContext, ImmNotifyIME, ImmReleaseContext, NI_COMPOSITIONSTR,
            },
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                PostMessageW, WM_APP, WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_STARTCOMPOSITION,
                WM_KEYDOWN, WM_NCDESTROY, WM_SYSKEYDOWN,
            },
        },
    };

    const CANCEL_BLURRED_IME: u32 = WM_APP + 1;
    const SUBCLASS_ID: usize = 0;

    pub fn cancel_on_blur(handle: WindowHandle<'_>) {
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = handle.hwnd.get() as HWND;
        // SAFETY: this is the current UI thread's live window; the subclass owns no pointers.
        unsafe {
            if SetWindowSubclass(
                hwnd,
                Some(ime_subclass),
                SUBCLASS_ID,
                BlurGuard::PendingCancel as usize,
            ) != 0
            {
                // IMM can reenter the window procedure. Cancel after the GPUI update returns.
                PostMessageW(hwnd, CANCEL_BLURRED_IME, 0, 0);
            }
        }
    }

    unsafe extern "system" fn ime_subclass(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        state: usize,
    ) -> LRESULT {
        let state = match state {
            n if n == BlurGuard::PendingCancel as usize => BlurGuard::PendingCancel,
            n if n == BlurGuard::Cancelling as usize => BlurGuard::Cancelling,
            _ => BlurGuard::AwaitingStart,
        };
        let event = match message {
            CANCEL_BLURRED_IME => Message::Cancel,
            WM_IME_STARTCOMPOSITION => Message::Start,
            WM_IME_COMPOSITION | WM_IME_CHAR => Message::Composition,
            WM_KEYDOWN | WM_SYSKEYDOWN => Message::KeyDown,
            _ => Message::Other,
        };
        let dispatch = state.dispatch(event);
        // SAFETY: the callback and IMM context belong to hwnd on this same thread.
        unsafe {
            if matches!(dispatch, Dispatch::Cancel | Dispatch::CancelThenForward) {
                SetWindowSubclass(hwnd, Some(ime_subclass), id, BlurGuard::Cancelling as usize);
                let context = ImmGetContext(hwnd);
                if !context.is_null() {
                    ImmNotifyIME(context, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                    ImmReleaseContext(hwnd, context);
                }
                SetWindowSubclass(
                    hwnd,
                    Some(ime_subclass),
                    id,
                    BlurGuard::AwaitingStart as usize,
                );
            }
            if dispatch == Dispatch::ForwardAndRelease || message == WM_NCDESTROY {
                RemoveWindowSubclass(hwnd, Some(ime_subclass), id);
            }
            if matches!(dispatch, Dispatch::Cancel | Dispatch::Drop) {
                return 0;
            }
            DefSubclassProc(hwnd, message, wparam, lparam)
        }
    }
}

#[cfg(windows)]
pub use native::cancel_on_blur;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose_text::ComposeText;

    #[test]
    fn blur_keeps_the_candidate_but_drops_old_results_before_the_next_start() {
        let mut subject = ComposeText::default();
        let mut message = ComposeText::default();
        subject.replace(None, "候補", 32, false, Some(None));
        assert!(subject.finish_composition_on_blur());
        assert_eq!(subject.committed(), "候補");

        for guard in [
            BlurGuard::PendingCancel,
            BlurGuard::Cancelling,
            BlurGuard::AwaitingStart,
        ] {
            let result = guard.dispatch(Message::Composition);
            if result == Dispatch::Forward {
                message.replace(None, "ni'hao", 32, true, None);
            }
            assert_eq!(result, Dispatch::Drop);
            assert_eq!(guard.dispatch(Message::Other), Dispatch::Forward);
        }
        assert_eq!(
            BlurGuard::PendingCancel.dispatch(Message::Cancel),
            Dispatch::Cancel
        );
        assert_eq!(
            BlurGuard::PendingCancel.dispatch(Message::KeyDown),
            Dispatch::CancelThenForward
        );
        assert_eq!(
            BlurGuard::AwaitingStart.dispatch(Message::Start),
            Dispatch::ForwardAndRelease
        );
        message.replace(None, "ni'hao", 32, true, Some(None));
        message.replace(None, "你好", 32, true, None);
        assert_eq!(message.committed(), "你好");
    }
}
