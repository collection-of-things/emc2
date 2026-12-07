//! Windows: GPUI leaves a resize border outside the client area on the left,
//! right and bottom, where translucent windows show bare acrylic. This
//! subclass moves those borders into the client area, so the app's frame
//! tint covers them, and keeps them as resize handles.

use raw_window_handle::{RawWindowHandle, WindowHandle};
use std::sync::atomic::{AtomicI32, Ordering};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DefWindowProcW, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLOSE, HTLEFT,
            HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOPLEFT, HTTOPRIGHT, IsZoomed, NCCALCSIZE_PARAMS,
            PostMessageW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowPos, WM_APP, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN,
        },
    },
};

const REFRAME: u32 = WM_APP + 0x20;
const SUBCLASS_ID: usize = 1;
static BORDER: AtomicI32 = AtomicI32::new(0);

pub fn extend_client_area(window: WindowHandle<'_>) {
    let RawWindowHandle::Win32(window) = window.as_raw() else {
        return;
    };
    let hwnd = window.hwnd.get() as HWND;
    // SAFETY: the current UI thread owns this window; the subclass owns no pointers.
    unsafe {
        if SetWindowSubclass(hwnd, Some(frame_subclass), SUBCLASS_ID, 0) != 0 {
            // Recalculated from the message loop, outside GPUI's window setup.
            PostMessageW(hwnd, REFRAME, 0, 0);
        }
    }
}

unsafe extern "system" fn frame_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: the subclass callback belongs to hwnd on this thread, and
    // WM_NCCALCSIZE with a nonzero wparam carries NCCALCSIZE_PARAMS.
    unsafe {
        match message {
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(frame_subclass), id);
            }
            REFRAME => {
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return 0;
            }
            WM_NCCALCSIZE if wparam != 0 && IsZoomed(hwnd) == 0 => {
                let params = lparam as *mut NCCALCSIZE_PARAMS;
                let window = (*params).rgrc[0];
                let result = DefSubclassProc(hwnd, message, wparam, lparam);
                let client = &mut (*params).rgrc[0];
                BORDER.store(client.left - window.left, Ordering::Relaxed);
                client.left = window.left;
                client.right = window.right;
                client.bottom = window.bottom;
                return result;
            }
            // GPUI offers a non-client mouse-down to the app first, and the
            // panes now covering the border consume it, so start the resize here.
            WM_NCLBUTTONDOWN
                if matches!(
                    wparam as u32,
                    HTLEFT
                        | HTRIGHT
                        | HTTOPLEFT
                        | HTTOPRIGHT
                        | HTBOTTOM
                        | HTBOTTOMLEFT
                        | HTBOTTOMRIGHT
                ) =>
            {
                return DefWindowProcW(hwnd, message, wparam, lparam);
            }
            WM_NCHITTEST if IsZoomed(hwnd) == 0 => {
                let hit = DefSubclassProc(hwnd, message, wparam, lparam);
                if matches!(hit as u32, HTCLOSE | HTMAXBUTTON | HTMINBUTTON) {
                    return hit;
                }
                return edge_hit(hwnd, lparam).map_or(hit, |edge| edge as LRESULT);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

fn edge_hit(hwnd: HWND, lparam: LPARAM) -> Option<u32> {
    let border = BORDER.load(Ordering::Relaxed);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: rect is a valid out-pointer for this window's bounds.
    if border <= 0 || unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let x = (lparam & 0xffff) as i16 as i32;
    let y = ((lparam >> 16) & 0xffff) as i16 as i32;
    let left = x < rect.left + border;
    let right = x >= rect.right - border;
    let top = y < rect.top + border;
    let bottom = y >= rect.bottom - border;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(HTTOPLEFT),
        (_, true, true, _) => Some(HTTOPRIGHT),
        (true, _, _, true) => Some(HTBOTTOMLEFT),
        (_, true, _, true) => Some(HTBOTTOMRIGHT),
        (true, ..) => Some(HTLEFT),
        (_, true, ..) => Some(HTRIGHT),
        (.., true) => Some(HTBOTTOM),
        _ => None,
    }
}
