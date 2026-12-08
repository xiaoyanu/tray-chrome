use super::*;
use std::cell::Cell;
use windows::{
    core::Param,
    Win32::{
        System::Threading::GetCurrentThreadId,
        UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
    },
};

thread_local! {
    // Native window callbacks also run while App is mutably borrowed.
    static RADIUS: Cell<u8> = const { Cell::new(preferences::DEFAULT_CORNER_RADIUS) };
    static POPUP_CLASS: Cell<Option<PCWSTR>> = const { Cell::new(None) };
}

pub(super) fn set_radius(radius: u8) {
    RADIUS.set(radius);
}

pub(super) fn radius() -> u8 {
    RADIUS.get()
}

pub(super) unsafe fn apply_popup(hwnd: HWND) {
    let mut bounds = RECT::default();
    if GetWindowRect(hwnd, &mut bounds).is_err() {
        return;
    }
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    if width <= 0 || height <= 0 {
        return;
    }
    let radius = ui::physical(i32::from(radius()), GetDpiForWindow(hwnd).max(96) as i32);
    let diameter = (radius * 2).min(width).min(height);
    let region = if diameter > 0 {
        // GDI omits the last row and column of a rounded rectangle region.
        CreateRoundRectRgn(0, 0, width + 1, height + 1, diameter, diameter)
    } else {
        CreateRectRgn(0, 0, width, height)
    };
    if !region.is_invalid()
        && SetWindowRgn(hwnd, Some(region), IsWindowVisible(hwnd).as_bool()) == 0
    {
        let _ = DeleteObject(region.into());
    }
}

pub(super) unsafe fn menu<T>(show: impl FnOnce() -> T) -> T {
    with_popup(w!("#32768"), show)
}

pub(super) unsafe fn message_box(
    owner: Option<HWND>,
    text: impl Param<PCWSTR>,
    title: impl Param<PCWSTR>,
    style: MESSAGEBOX_STYLE,
) -> MESSAGEBOX_RESULT {
    with_popup(w!("#32770"), || MessageBoxW(owner, text, title, style))
}

unsafe fn with_popup<T>(class: PCWSTR, show: impl FnOnce() -> T) -> T {
    // User32 creates the menu or dialog HWND inside its modal loop.
    let previous = POPUP_CLASS.replace(Some(class));
    let hook = if previous.is_none() {
        SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            None,
            Some(popup_proc),
            std::process::id(),
            GetCurrentThreadId(),
            WINEVENT_OUTOFCONTEXT,
        )
    } else {
        HWINEVENTHOOK::default()
    };
    let result = show();
    if !hook.is_invalid() {
        let _ = UnhookWinEvent(hook);
    }
    POPUP_CLASS.set(previous);
    result
}

unsafe extern "system" fn popup_proc(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 || child != 0 || !IsWindowVisible(hwnd).as_bool() {
        return;
    }
    if let Some(expected) = POPUP_CLASS.get() {
        let mut class = [0u16; 8];
        let length = GetClassNameW(hwnd, &mut class).max(0) as usize;
        if &class[..length] == expected.as_wide() {
            apply_popup(hwnd);
        }
    }
}
