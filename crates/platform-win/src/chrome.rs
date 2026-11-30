use windows_sys::Win32::Foundation::{BOOL, HWND};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW,
    WS_EX_LAYERED,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1: u32 = 19;

/// Paints the title bar dark. Windows 10 changed the attribute id in 20H1, so
/// both are tried and the older one is the fallback.
pub fn set_dark_titlebar(hwnd: HWND, dark: bool) {
    let flag: BOOL = dark.into();
    let ptr = std::ptr::from_ref(&flag).cast();
    let size = size_of::<BOOL>() as u32;
    unsafe {
        if DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ptr, size) != 0 {
            DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1, ptr, size);
        }
    }
}

/// Uniform window translucency. 255 is opaque.
pub fn set_opacity(hwnd: HWND, alpha: u8) {
    if alpha == 255 {
        return;
    }
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
    }
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    std::os::windows::ffi::OsStrExt::encode_wide(std::ffi::OsStr::new(s))
        .chain(std::iter::once(0))
        .collect()
}

/// Native modal confirmation. Returns true when the user chose to continue.
pub fn confirm(hwnd: HWND, title: &str, body: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
    };

    let body = wide(body);
    let title = wide(title);

    // MB_DEFBUTTON2 puts the focus on "No": a stray Enter must not paste.
    let answer = unsafe {
        MessageBoxW(
            hwnd,
            body.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    answer == IDYES
}

// 0 is TrackPopupMenu's "nothing picked", so no item may use it as an id.
pub fn popup_menu(hwnd: HWND, items: &[(u32, &str)]) -> u32 {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MF_STRING, TPM_NONOTIFY,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    };

    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return 0;
        }
        for (id, label) in items {
            let label = wide(label);
            AppendMenuW(menu, MF_STRING, *id as usize, label.as_ptr());
        }
        let mut at = POINT { x: 0, y: 0 };
        let picked = if GetCursorPos(&mut at) == 0 {
            0
        } else {
            // Without TPM_RETURNCMD the pick is posted as a WM_COMMAND, which
            // winit never hands to the app.
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                0,
                hwnd,
                std::ptr::null(),
            )
        };
        DestroyMenu(menu);
        picked as u32
    }
}

/// Half-period of the caret blink, as configured in Windows. `None` when the
/// user turned blinking off in accessibility settings, which must be honoured
/// (docs/05 §3.2 row 5: blinking is a photosensitivity and vestibular concern).
pub fn caret_blink() -> Option<std::time::Duration> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime;
    match unsafe { GetCaretBlinkTime() } {
        0 | u32::MAX => None,
        ms => Some(std::time::Duration::from_millis(ms as u64)),
    }
}
