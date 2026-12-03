//! Windows native integration that must run outside GPUI's render/update borrow.

use std::{cell::RefCell, rc::Rc};

use gpui::{App, Window};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DefWindowProcW, HTCAPTION, WM_NCDESTROY, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
        },
    },
};
use wry::{
    WebContext, WebView,
    raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle},
};

/// A copied native handle, used only by a foreground task on the window thread.
pub(crate) struct Parent(RawWindowHandle);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // This wrapper never leaves the UI thread; startup first checks that
        // GPUI still owns the window it came from.
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

/// WebView2 synchronously pumps messages during build. Creating it while an
/// App, Window or entity is borrowed lets those messages reenter that borrow
/// (and a panic in a Windows callback aborts the process).
pub(crate) struct Pending(Rc<RefCell<Option<Result<WebView, String>>>>);

impl Pending {
    pub(crate) fn start(
        window: &Window,
        cx: &App,
        build: impl FnOnce(&Parent, &mut WebContext) -> Result<WebView, String> + 'static,
    ) -> Result<Self, String> {
        let parent = Parent(
            HasWindowHandle::window_handle(window)
                .map_err(|e| e.to_string())?
                .as_raw(),
        );
        let window = window.window_handle();
        let result = Rc::new(RefCell::new(None));
        let output = result.clone();
        cx.spawn(async move |cx| {
            if Rc::strong_count(&output) == 1 || window.update(cx, |_, _, _| ()).is_err() {
                return;
            }
            // Keep data out of the installation folder, which may be read-only.
            let built = (|| {
                let dir = dirs::data_local_dir()
                    .ok_or("Couldn't locate local application data")?
                    .join("GX/WebView2");
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("Couldn't create browser data: {e}"))?;
                let mut context = WebContext::new(Some(dir));
                build(&parent, &mut context)
            })();
            *output.borrow_mut() = Some(built);
            crate::wake::poke();
        })
        .detach();
        Ok(Self(result))
    }

    pub(crate) fn take(&self) -> Option<Result<WebView, String>> {
        self.0.borrow_mut().take()
    }
}

/// GPUI routes nonclient clicks through client-area handlers. Keep caption
/// dragging and double-click maximize in Windows' default procedure so a
/// client handler cannot swallow them.
pub(crate) fn enable_native_caption(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    unsafe {
        if SetWindowSubclass(handle.hwnd.get() as HWND, Some(caption_proc), 1, 0) == 0 {
            eprintln!("gx: couldn't install native caption handling");
        }
    }
}

unsafe extern "system" fn caption_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if matches!(msg, WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK) && wparam == HTCAPTION as usize {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(caption_proc), id);
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    static SWALLOWED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn swallow_caption(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        if msg == WM_NCLBUTTONDBLCLK {
            SWALLOWED.fetch_add(1, Ordering::SeqCst);
            return 0;
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    #[test]
    fn native_caption_bypasses_client_handlers() {
        // A real HWND with a handler that swallows caption clicks, like a
        // client-area GPUI handler. No GX login or graphics device is needed.
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                100,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            assert_ne!(SetWindowSubclass(hwnd, Some(swallow_caption), 2, 0), 0);
            SendMessageW(hwnd, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
            assert_eq!(SWALLOWED.load(Ordering::SeqCst), 1);
            assert_eq!(IsZoomed(hwnd), 0);

            assert_ne!(SetWindowSubclass(hwnd, Some(caption_proc), 1, 0), 0);
            SendMessageW(hwnd, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, 0);
            let maximized = IsZoomed(hwnd);
            let swallowed = SWALLOWED.load(Ordering::SeqCst);
            DestroyWindow(hwnd);
            assert_ne!(maximized, 0, "Windows must handle double-click maximize");
            assert_eq!(
                swallowed, 1,
                "the client handler must not receive caption clicks"
            );
        }
    }
}
