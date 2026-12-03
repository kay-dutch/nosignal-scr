//! Platform odds and ends: macOS simple fullscreen, the Windows preview
//! embedding and the settings dialog.

use winit::window::Window;

/// Make a saver window cover its screen without the Spaces animation.
pub fn simple_fullscreen(window: &Window) {
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowExtMacOS;
        window.set_simple_fullscreen(true);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
    }
}

/// Make the window's unpainted area black instead of whatever Windows had
/// there (white or stale pixels: winit registers its window class with no
/// background brush).  It shows only in the instant between a window
/// appearing and the first frame reaching it.  Elsewhere nothing.
#[allow(unused_variables)]
pub fn black_background(window: &Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GCLP_HBRBACKGROUND, SetClassLongPtrW};
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(h) = handle.as_raw() else {
            return;
        };
        // SAFETY: a live HWND winit just created; the stock brush is owned
        // by the system and never needs freeing.  The setting belongs to
        // winit's window class, which only our windows use.
        unsafe {
            SetClassLongPtrW(
                h.hwnd.get() as HWND,
                GCLP_HBRBACKGROUND,
                GetStockObject(BLACK_BRUSH) as isize,
            );
        }
    }
}

/// Open `url` in the default browser.  Returns whether that was handed
/// over (the browser itself may still fail).
pub fn open_url(url: &str) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let (verb, target) = (wide("open"), wide(url));
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the
        // call; no parent window, parameters or directory.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecute reports success as a value above 32.
        result as isize > 32
    }
    #[cfg(not(windows))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(opener).arg(url).spawn().is_ok()
    }
}

/// Windows preview (`/p hwnd`): re-parent our window into the control
/// panel's little monitor picture and size it to fill it.
#[allow(unused_variables)]
pub fn embed_in_parent(window: &Window, parent: isize) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_STYLE, GetClientRect, MoveWindow, SW_SHOW, SetParent, SetWindowLongPtrW,
            ShowWindow, WS_CHILD, WS_VISIBLE,
        };
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(h) = handle.as_raw() else {
            return;
        };
        let hwnd = h.hwnd.get() as HWND;
        let parent = parent as HWND;
        // SAFETY: both handles are valid HWNDs: ours was just created by
        // winit, and the parent was given to us by the screensaver host.
        unsafe {
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(parent, &mut rect);
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_CHILD | WS_VISIBLE) as isize);
            SetParent(hwnd, parent);
            MoveWindow(
                hwnd,
                0,
                0,
                rect.right - rect.left,
                rect.bottom - rect.top,
                1,
            );
            ShowWindow(hwnd, SW_SHOW);
        }
    }
}

/// Whether the host's window (the `/p` preview's parent) still exists;
/// always true elsewhere.  When the control panel closes, or another saver
/// is picked, the preview must go too instead of lingering hidden.
pub fn parent_alive(parent: isize) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
        // SAFETY: IsWindow accepts any value and only reports on it.
        unsafe { IsWindow(parent as HWND) != 0 }
    }
    #[cfg(not(windows))]
    {
        let _ = parent;
        true
    }
}

/// Where the mouse pointer is on the whole desktop, regardless of which
/// window has focus.  Saver mode polls this so it exits on movement even
/// when another window stole the focus.
pub fn global_mouse_position() -> Option<(f64, f64)> {
    #[cfg(target_os = "macos")]
    {
        let p = objc2_app_kit::NSEvent::mouseLocation();
        Some((p.x, p.y))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT { x: 0, y: 0 };
        // SAFETY: `pt` is a valid, writable POINT for the duration of the call.
        if unsafe { GetCursorPos(&mut pt) } != 0 {
            Some((f64::from(pt.x), f64::from(pt.y)))
        } else {
            None
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

/// Extra arguments saved for the installed Windows screensaver, in the
/// registry value `HKCU\Software\NoSignal\Args` (a string, split on
/// whitespace).  Empty elsewhere.
pub fn saved_args() -> Vec<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW,
        };
        let key: Vec<u16> = "Software\\NoSignal"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let name: Vec<u16> = "Args".encode_utf16().chain(std::iter::once(0)).collect();
        let mut buf = vec![0u16; 4096];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: the key and value names are NUL-terminated UTF-16; `buf`
        // is `size` bytes long and `size` is updated by the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return Vec::new();
        }
        let len = (size as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]);
        text.trim_end_matches('\0')
            .split_whitespace()
            .map(str::to_string)
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}
