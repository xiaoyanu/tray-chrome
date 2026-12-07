use super::*;

pub const EDGE: i32 = 6;
pub const NAV: i32 = 50;
pub const TABS: i32 = 36;
pub const FIND_ROW: i32 = 42;
pub const STATUS: i32 = 24;

pub(super) struct Bands {
    pub page: RECT,
    pub sheet: Option<RECT>,
    pub status: Option<RECT>,
    pub dpi: i32,
}

impl Bands {
    pub fn new(app: &App, client: RECT, dpi: i32, caption: &str) -> Self {
        let scale = |value| physical(value, dpi);
        let edge = scale(EDGE);
        let tabs = if !app.clean && app.tabs.len() > 1 {
            TABS
        } else {
            0
        };
        let nav = if app.clean { 0 } else { NAV };
        let top = edge
            + scale(
                FIND_ROW * i32::from(app.find.open)
                    + if app.preferences.address_at_top {
                        nav + tabs
                    } else {
                        0
                    },
            );
        let bottom = (client.bottom
            - edge
            - scale(if app.preferences.address_at_top {
                0
            } else {
                nav + tabs
            }))
        .max(top);
        let page = RECT {
            left: edge,
            top,
            right: (client.right - edge).max(edge),
            bottom,
        };
        let sheet = if app.more_open || app.zoom_open || app.opacity_preview.is_some() {
            let (width, height) = if app.more_open { (324, 336) } else { (260, 80) };
            let inset = scale(5);
            let available = (bottom - top - inset * 2).max(0);
            let height = scale(height).min(available);
            let right = (page.right - inset).max(edge);
            let left = (right - scale(width)).max(edge + inset);
            let y = if app.preferences.address_at_top {
                top + inset
            } else {
                bottom - height - inset
            };
            (right > left && height > 0).then_some(RECT {
                left,
                top: y,
                right,
                bottom: y + height,
            })
        } else {
            None
        };
        let status = (!caption.is_empty() && sheet.is_none()).then_some(RECT {
            left: page.left,
            top: (page.bottom - scale(STATUS)).max(page.top),
            right: (page.left + scale(18 + caption.chars().count() as i32 * 7)).min(page.right),
            bottom: page.bottom,
        });
        Self {
            page,
            sheet,
            status,
            dpi,
        }
    }
}

pub(super) fn physical(logical: i32, dpi: i32) -> i32 {
    (logical * dpi + 48) / 96
}

pub(super) unsafe fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let mut area = RECT::default();
    let _ = GetWindowRect(hwnd, &mut area);
    let x = lparam.0 as i16 as i32;
    let y = (lparam.0 >> 16) as i16 as i32;
    let edge = physical(EDGE, GetDpiForWindow(hwnd).max(96) as i32);
    let clean = APP.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|state| state.as_ref().map(|app| app.clean))
            .unwrap_or(false)
    });
    let middle = (area.right - area.left) / 3;
    if clean && y < area.top + edge && x >= area.left + middle && x < area.right - middle {
        return LRESULT(HTCAPTION as isize);
    }
    let hit = match (
        x < area.left + edge,
        x >= area.right - edge,
        y < area.top + edge,
        y >= area.bottom - edge,
    ) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, _, _, _) => HTLEFT,
        (_, true, _, _) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => HTCLIENT,
    };
    LRESULT(hit as isize)
}

pub(super) unsafe fn shape(hwnd: HWND, radius: u8) {
    if radius == 0 {
        SetWindowRgn(hwnd, None, true);
        return;
    }
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let corner = physical(i32::from(radius) * 2, GetDpiForWindow(hwnd).max(96) as i32)
        .min(client.right.min(client.bottom).max(1));
    let region = CreateRoundRectRgn(0, 0, client.right + 1, client.bottom + 1, corner, corner);
    if !region.is_invalid() && SetWindowRgn(hwnd, Some(region), true) == 0 {
        let _ = DeleteObject(HGDIOBJ(region.0));
    }
}

thread_local! {
    static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn set_theme(dark: bool) {
    DARK.set(dark);
}

pub(super) unsafe fn erase(hwnd: HWND, dc: HDC) {
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let color = if DARK.get() { 0x29201b } else { 0xf6f3f0 };
    let brush = CreateSolidBrush(COLORREF(color));
    FillRect(dc, &client, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
}

pub(super) unsafe fn toolbar_anchor(app: &App) -> (POINT, TRACK_POPUP_MENU_FLAGS) {
    let mut rect = RECT::default();
    let _ = GetWindowRect(app.hwnd, &mut rect);
    let dpi = GetDpiForWindow(app.hwnd).max(96) as i32;
    let x = rect.right - physical(EDGE + 28, dpi);
    let tabs = i32::from(app.tabs.len() > 1 && !app.clean) * TABS;
    if app.preferences.address_at_top {
        (
            POINT {
                x,
                y: rect.top + physical(EDGE + tabs + NAV, dpi),
            },
            TPM_TOPALIGN | TPM_RIGHTALIGN,
        )
    } else {
        (
            POINT {
                x,
                y: rect.bottom - physical(EDGE + NAV + tabs, dpi),
            },
            TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
        )
    }
}
