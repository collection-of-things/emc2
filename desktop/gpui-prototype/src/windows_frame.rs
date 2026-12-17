//! Windows: GPUI leaves a resize border outside the client area on the left,
//! right and bottom, where translucent windows show bare acrylic. This
//! subclass moves those borders into the client area, so the app's frame
//! tint covers them, and keeps them as resize handles. The outer window uses
//! native rounded corners, with a DPI-aware region on older Windows versions.

use raw_window_handle::{RawWindowHandle, WindowHandle};
use std::sync::atomic::{AtomicI32, Ordering};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
        Gdi::{
            CreateRectRgn, CreateRoundRectRgn, DeleteObject, EqualRgn, GetWindowRgn, SetWindowRgn,
        },
    },
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DefWindowProcW, GetWindowLongPtrW, GetWindowRect, GWL_STYLE, HTBOTTOM, HTBOTTOMLEFT,
            HTBOTTOMRIGHT, HTCLOSE, HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTRIGHT, HTTOPLEFT,
            HTTOPRIGHT, IsIconic, IsZoomed, NCCALCSIZE_PARAMS, PostMessageW, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
            WM_APP, WM_DPICHANGED, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN,
            WM_SIZE, WS_CAPTION,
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
    // GPUI hides the native title bar and draws its own caption buttons. The
    // native WS_CAPTION style still exposes an empty title bar with 1px-high
    // Minimize/Maximize/Close accessibility targets, so strip only that style
    // and keep resize, minimize and maximize working.
    strip_native_caption(hwnd);
    // SAFETY: the current UI thread owns this window; the subclass owns no pointers.
    unsafe {
        // Windows 11 owns its antialiased rounding, shadows and maximize policy.
        // Earlier Windows versions reject this hint; clip their native surface
        // instead, including the backdrop material, without a GPUI rounded quad.
        let fallback = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &DWMWCP_ROUND as *const _ as _,
            size_of::<i32>() as u32,
        ) < 0;
        if SetWindowSubclass(
            hwnd,
            Some(frame_subclass),
            SUBCLASS_ID,
            usize::from(fallback),
        ) != 0
        {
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
    fallback: usize,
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
                if fallback != 0 {
                    round_fallback(hwnd);
                }
                return 0;
            }
            WM_SIZE | WM_DPICHANGED if fallback != 0 => {
                let result = DefSubclassProc(hwnd, message, wparam, lparam);
                round_fallback(hwnd);
                return result;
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

/// Removes the native caption style while preserving the window's other frame
/// flags. GPUI redraws the frame on the following REFRAME message.
fn strip_native_caption(hwnd: HWND) {
    // SAFETY: hwnd is the live window owned by this UI thread.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_CAPTION as isize));
    }
}

/// Legacy Windows has no compositor corner preference. Clip the native window,
/// not just the GPUI fill, so acrylic cannot leak through square corner pixels.
fn round_fallback(hwnd: HWND) {
    // SAFETY: all handles belong to this UI thread. Successful SetWindowRgn
    // transfers region ownership to Windows; all other GDI regions are deleted.
    unsafe {
        if IsIconic(hwnd) != 0 {
            return;
        }
        let current = CreateRectRgn(0, 0, 0, 0);
        if current.is_null() {
            return;
        }
        let has_region = GetWindowRgn(hwnd, current) != 0;
        if IsZoomed(hwnd) != 0 {
            DeleteObject(current);
            if has_region {
                SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            }
            return;
        }
        let mut bounds = RECT::default();
        if GetWindowRect(hwnd, &mut bounds) == 0 {
            DeleteObject(current);
            return;
        }
        let diameter = 16 * GetDpiForWindow(hwnd).max(96) as i32 / 96;
        // GDI excludes the supplied bottom/right boundary; +1 preserves every
        // straight edge pixel rather than shaving a pixel off the app window.
        let rounded = CreateRoundRectRgn(
            0,
            0,
            bounds.right - bounds.left + 1,
            bounds.bottom - bounds.top + 1,
            diameter,
            diameter,
        );
        if !rounded.is_null() {
            // SetWindowRgn emits window-position messages and may re-enter here.
            // Comparing the OS-owned shape avoids redundant work and recursion.
            if EqualRgn(current, rounded) != 0 || SetWindowRgn(hwnd, rounded, 1) == 0 {
                DeleteObject(rounded);
            }
        }
        DeleteObject(current);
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Graphics::Gdi::{CreateRectRgn, DeleteObject, GetRgnBox, GetWindowRgn, PtInRegion},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GWL_STYLE, GetWindowLongPtrW, SendMessageW,
            SetWindowLongPtrW, WM_SIZE, WS_CAPTION, WS_MAXIMIZE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
            WS_POPUP, WS_THICKFRAME,
        },
    };

    struct TestWindow(HWND);
    impl Drop for TestWindow {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }

    fn assert_rounded(hwnd: HWND, width: i32, height: i32) {
        unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            assert!(!region.is_null());
            let kind = GetWindowRgn(hwnd, region);
            let mut bounds = RECT::default();
            GetRgnBox(region, &mut bounds);
            let corners = [
                (0, 0),
                (width - 1, 0),
                (0, height - 1),
                (width - 1, height - 1),
            ]
            .map(|(x, y)| PtInRegion(region, x, y));
            let edges = [
                (width / 2, 0),
                (0, height / 2),
                (width - 1, height / 2),
                (width / 2, height - 1),
            ]
            .map(|(x, y)| PtInRegion(region, x, y));
            DeleteObject(region);
            assert_ne!(kind, 0, "native window frame has no rounded region");
            assert_eq!(
                (bounds.left, bounds.top, bounds.right, bounds.bottom),
                (0, 0, width, height)
            );
            assert_eq!(corners, [0; 4], "all four corners must expose the backdrop");
            assert!(
                edges.into_iter().all(|inside| inside != 0),
                "straight edges must not be clipped"
            );
        }
    }

    #[test]
    fn strips_only_the_native_caption_style() {
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                std::ptr::null(),
                WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX,
                0,
                0,
                320,
                240,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let _window = TestWindow(hwnd);
            strip_native_caption(hwnd);
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            assert_eq!(style & WS_CAPTION, 0);
            assert_eq!(
                style & (WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX),
                WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX
            );
        }
    }

    #[test]
    fn fallback_rounds_all_corners_resizes_and_restores_after_maximize() {
        // Hidden, account-free Win32 window: exercise the real message subclass
        // and GDI region ownership, including SetWindowRgn's re-entrant messages.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                320,
                240,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let _window = TestWindow(hwnd);
            assert_ne!(
                SetWindowSubclass(hwnd, Some(frame_subclass), SUBCLASS_ID, 1),
                0
            );
            SendMessageW(hwnd, REFRAME, 0, 0);
            assert_rounded(hwnd, 320, 240);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                640,
                480,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
            );
            assert_rounded(hwnd, 640, 480);
            // Change the hidden window's native maximize state without showing it.
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_MAXIMIZE) as isize);
            SendMessageW(hwnd, WM_SIZE, 0, 0);
            let region = CreateRectRgn(0, 0, 0, 0);
            let kind = GetWindowRgn(hwnd, region);
            DeleteObject(region);
            assert_eq!(kind, 0, "maximized windows must not keep rounded clipping");
            SetWindowLongPtrW(hwnd, GWL_STYLE, WS_POPUP as isize);
            SendMessageW(hwnd, WM_SIZE, 0, 0);
            assert_rounded(hwnd, 640, 480);
        }
    }
}
