#[derive(Clone, Copy)]
#[repr(usize)]
enum BlurGuard {
    PendingCancel,
    PendingCancelAfterResult,
    Cancelling,
    AwaitingResult,
}

#[derive(Clone, Copy)]
enum Message {
    Cancel,
    NewInput,
    Result,
    CompositionUpdate,
    Expire,
    Other,
}

#[derive(PartialEq, Eq, Debug)]
enum Dispatch {
    Cancel,
    CancelThenForward,
    ConsumeBeforeCancel,
    Ignore,
    DropAndRelease,
    Forward,
    ForwardAndRelease,
}

impl BlurGuard {
    fn dispatch(self, message: Message) -> Dispatch {
        match (self, message) {
            (Self::PendingCancel | Self::PendingCancelAfterResult, Message::Cancel) => {
                Dispatch::Cancel
            }
            (Self::PendingCancel | Self::PendingCancelAfterResult, Message::NewInput) => {
                Dispatch::CancelThenForward
            }
            (Self::PendingCancel, Message::Result) => Dispatch::ConsumeBeforeCancel,
            (Self::Cancelling | Self::AwaitingResult, Message::Result) => Dispatch::DropAndRelease,
            (Self::Cancelling | Self::AwaitingResult, Message::NewInput | Message::Expire) => {
                Dispatch::ForwardAndRelease
            }
            (_, Message::CompositionUpdate) => Dispatch::Ignore,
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
                CPS_CANCEL, GCS_RESULTSTR, ImmGetContext, ImmGetOpenStatus, ImmNotifyIME,
                ImmReleaseContext, NI_COMPOSITIONSTR,
            },
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                PostMessageW, WM_APP, WM_CHAR, WM_DEADCHAR, WM_IME_CHAR, WM_IME_COMPOSITION,
                WM_IME_KEYDOWN, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_MOUSEFIRST, WM_MOUSELAST,
                WM_MOUSEMOVE, WM_NCDESTROY, WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN,
            },
        },
    };

    const CANCEL_BLURRED_IME: u32 = WM_APP + 1;
    const EXPIRE_BLURRED_IME: u32 = WM_APP + 2;
    const SUBCLASS_ID: usize = 0;

    pub fn ime_is_open(handle: WindowHandle<'_>) -> bool {
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return false;
        };
        let hwnd = handle.hwnd.get() as HWND;
        // SAFETY: the current UI thread owns the window and releases its context.
        unsafe {
            let context = ImmGetContext(hwnd);
            if context.is_null() {
                return false;
            }
            let open = ImmGetOpenStatus(context) != 0;
            ImmReleaseContext(hwnd, context);
            open
        }
    }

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
                if PostMessageW(hwnd, CANCEL_BLURRED_IME, 0, 0) == 0 {
                    RemoveWindowSubclass(hwnd, Some(ime_subclass), SUBCLASS_ID);
                }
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
            n if n == BlurGuard::PendingCancelAfterResult as usize => {
                BlurGuard::PendingCancelAfterResult
            }
            n if n == BlurGuard::Cancelling as usize => BlurGuard::Cancelling,
            _ => BlurGuard::AwaitingResult,
        };
        let event = match message {
            CANCEL_BLURRED_IME => Message::Cancel,
            EXPIRE_BLURRED_IME => Message::Expire,
            WM_IME_COMPOSITION if lparam & GCS_RESULTSTR as LPARAM != 0 => Message::Result,
            WM_IME_COMPOSITION => Message::CompositionUpdate,
            WM_IME_CHAR => Message::Result,
            WM_IME_STARTCOMPOSITION
            | WM_IME_KEYDOWN
            | WM_KEYDOWN
            | WM_SYSKEYDOWN
            | WM_CHAR
            | WM_SYSCHAR
            | WM_DEADCHAR
            | WM_SYSDEADCHAR => Message::NewInput,
            WM_MOUSEFIRST..=WM_MOUSELAST if message != WM_MOUSEMOVE => Message::NewInput,
            _ => Message::Other,
        };
        let dispatch = state.dispatch(event);
        // SAFETY: the callback and IMM context belong to hwnd on this same thread.
        unsafe {
            if dispatch == Dispatch::ConsumeBeforeCancel {
                SetWindowSubclass(
                    hwnd,
                    Some(ime_subclass),
                    id,
                    BlurGuard::PendingCancelAfterResult as usize,
                );
                return 0;
            }
            if matches!(dispatch, Dispatch::Cancel | Dispatch::CancelThenForward) {
                if matches!(state, BlurGuard::PendingCancelAfterResult) {
                    RemoveWindowSubclass(hwnd, Some(ime_subclass), id);
                } else {
                    SetWindowSubclass(hwnd, Some(ime_subclass), id, BlurGuard::Cancelling as usize);
                }
                let context = ImmGetContext(hwnd);
                if !context.is_null() {
                    ImmNotifyIME(context, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                    ImmReleaseContext(hwnd, context);
                }
                // Only extend the guard if cancellation did not synchronously consume a result.
                let mut current = 0;
                if windows_sys::Win32::UI::Shell::GetWindowSubclass(
                    hwnd,
                    Some(ime_subclass),
                    id,
                    &mut current,
                ) != 0
                    && current == BlurGuard::Cancelling as usize
                {
                    if dispatch == Dispatch::CancelThenForward
                        || SetWindowSubclass(
                            hwnd,
                            Some(ime_subclass),
                            id,
                            BlurGuard::AwaitingResult as usize,
                        ) == 0
                        || PostMessageW(hwnd, EXPIRE_BLURRED_IME, 0, 0) == 0
                    {
                        RemoveWindowSubclass(hwnd, Some(ime_subclass), id);
                    }
                }
            }
            if matches!(
                dispatch,
                Dispatch::ForwardAndRelease | Dispatch::DropAndRelease
            ) || message == WM_NCDESTROY
            {
                RemoveWindowSubclass(hwnd, Some(ime_subclass), id);
            }
            if matches!(
                dispatch,
                Dispatch::Cancel | Dispatch::DropAndRelease | Dispatch::Ignore
            ) || matches!(event, Message::Cancel | Message::Expire)
            {
                return 0;
            }
            DefSubclassProc(hwnd, message, wparam, lparam)
        }
    }
}

#[cfg(windows)]
pub use native::{cancel_on_blur, ime_is_open};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose_text::ComposeText;

    #[test]
    fn blur_drops_one_old_result_and_allows_a_new_startless_commit() {
        let mut subject = ComposeText::default();
        let mut message = ComposeText::default();
        subject.replace(None, "候補", 32, false, Some(None));
        assert!(subject.finish_composition_on_blur(true));
        assert_eq!(subject.committed(), "候補");

        for guard in [BlurGuard::Cancelling, BlurGuard::AwaitingResult] {
            assert_eq!(guard.dispatch(Message::Result), Dispatch::DropAndRelease);
            assert_eq!(guard.dispatch(Message::Other), Dispatch::Forward);
        }
        assert_eq!(
            BlurGuard::PendingCancel.dispatch(Message::Result),
            Dispatch::ConsumeBeforeCancel
        );
        assert_eq!(
            BlurGuard::PendingCancelAfterResult.dispatch(Message::Result),
            Dispatch::Forward
        );
        assert_eq!(
            BlurGuard::PendingCancelAfterResult.dispatch(Message::Cancel),
            Dispatch::Cancel
        );
        assert_eq!(
            BlurGuard::PendingCancel.dispatch(Message::Cancel),
            Dispatch::Cancel
        );
        assert_eq!(
            BlurGuard::PendingCancel.dispatch(Message::NewInput),
            Dispatch::CancelThenForward
        );
        assert_eq!(
            BlurGuard::AwaitingResult.dispatch(Message::NewInput),
            Dispatch::ForwardAndRelease
        );
        assert_eq!(
            BlurGuard::AwaitingResult.dispatch(Message::Expire),
            Dispatch::ForwardAndRelease
        );
        message.replace(None, " ", 32, true, None);
        message.replace(None, "ni'hao", 32, true, Some(None));
        message.replace(None, "你好", 32, true, None);
        assert_eq!(message.committed(), " 你好");
    }
}
