use super::*;
use std::cell::Cell;

pub const EDGE: i32 = 6;
pub const WINDOW_GUTTER: i32 = 44;
pub const NAV: i32 = 50;
pub const TABS: i32 = 36;
pub const FIND_ROW: i32 = 42;
pub const STATUS: i32 = 24;

pub(super) struct Bands {
    pub content: RECT,
    pub page: RECT,
    pub radius: i32,
    pub sheet: Option<RECT>,
    pub status: Option<RECT>,
    pub dpi: i32,
}

impl Bands {
    pub fn new(app: &App, client: RECT, dpi: i32, caption: &str) -> Self {
        let scale = |value| physical(value, dpi);
        let content = inset(client, scale(WINDOW_GUTTER));
        let radius = if app.preferences.rounded {
            scale(i32::from(app.preferences.radius)).min(
                (content.right - content.left)
                    .min(content.bottom - content.top)
                    .max(0)
                    / 2,
            )
        } else {
            0
        };
        let edge = scale(EDGE);
        let tabs = if !app.clean && app.tabs.len() > 1 {
            TABS
        } else {
            0
        };
        let nav = if app.clean { 0 } else { NAV };
        let top = content.top
            + edge
            + scale(
                FIND_ROW * i32::from(app.find.open)
                    + if app.preferences.address_at_top {
                        nav + tabs
                    } else {
                        0
                    },
            );
        let bottom = (content.bottom
            - edge
            - scale(if app.preferences.address_at_top {
                0
            } else {
                nav + tabs
            }))
        .max(top);
        let page = RECT {
            left: content.left + edge,
            top,
            right: (content.right - edge).max(content.left + edge),
            bottom,
        };
        let sheet = if app.more_open || app.zoom_open || app.opacity_preview.is_some() {
            let (width, height) = if app.more_open { (324, 336) } else { (260, 80) };
            let inset = scale(5);
            let available = (bottom - top - inset * 2).max(0);
            let height = scale(height).min(available);
            let right = (page.right - inset).max(page.left);
            let left = (right - scale(width)).max(page.left + inset);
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
            content,
            page,
            radius,
            sheet,
            status,
            dpi,
        }
    }

    pub fn page_clip(&self) -> PageClip {
        PageClip {
            page: self.page,
            content: self.content,
            radius: self.radius,
        }
    }
}

pub(super) fn physical(logical: i32, dpi: i32) -> i32 {
    (logical * dpi + 48) / 96
}

fn inset(rect: RECT, margin: i32) -> RECT {
    RECT {
        left: rect.left + margin,
        top: rect.top + margin,
        right: rect.right - margin,
        bottom: rect.bottom - margin,
    }
}

pub(super) unsafe fn content_bounds(hwnd: HWND) -> Result<RECT> {
    let mut bounds = RECT::default();
    GetWindowRect(hwnd, &mut bounds)?;
    Ok(inset(
        bounds,
        physical(WINDOW_GUTTER, GetDpiForWindow(hwnd).max(96) as i32),
    ))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PageClip {
    page: RECT,
    content: RECT,
    radius: i32,
}

impl PageClip {
    pub unsafe fn region(self) -> HRGN {
        let page = CreateRectRgnIndirect(&self.page);
        if self.radius > 0 && !page.is_invalid() {
            // Leave the antialiased CSS outline visible around the native page layer.
            let inner = inset(self.content, 1);
            let diameter = (self.radius - 1) * 2;
            let outline = CreateRoundRectRgn(
                inner.left,
                inner.top,
                inner.right,
                inner.bottom,
                diameter,
                diameter,
            );
            if !outline.is_invalid() {
                CombineRgn(Some(page), Some(page), Some(outline), RGN_AND);
                let _ = DeleteObject(HGDIOBJ(outline.0));
            }
        }
        page
    }
}

pub(super) struct PageHost {
    pub hwnd: HWND,
    layout: Cell<Option<(RECT, Option<PageClip>)>>,
}

impl PageHost {
    pub unsafe fn new(parent: HWND, instance: HINSTANCE) -> Result<Self> {
        let hwnd = CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            w!("Static"),
            w!(""),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            Some(instance),
            None,
        )?;
        if !SetWindowSubclass(hwnd, Some(page_host_proc), 1, 0).as_bool() {
            let error = Error::from_thread();
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
        Ok(Self {
            hwnd,
            layout: Cell::new(None),
        })
    }

    pub unsafe fn layout(&self, client: RECT, clip: Option<PageClip>) {
        let previous = self.layout.get();
        if previous.is_none_or(|(size, _)| size != client) {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                client.right,
                client.bottom,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        if previous.is_none_or(|(_, old_clip)| old_clip != clip) {
            if let Some(clip) = clip {
                let region = clip.region();
                if !region.is_invalid() && SetWindowRgn(self.hwnd, Some(region), true) == 0 {
                    let _ = DeleteObject(HGDIOBJ(region.0));
                }
            }
            let _ = ShowWindow(
                self.hwnd,
                if clip.is_some() {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_HIDE
                },
            );
        }
        self.layout.set(Some((client, clip)));
    }
}

unsafe extern "system" fn page_host_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut paint);
            let _ = EndPaint(hwnd, &paint);
            LRESULT(0)
        }
        _ => DefSubclassProc(hwnd, msg, wparam, lparam),
    }
}

pub(super) unsafe fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let Ok(area) = content_bounds(hwnd) else {
        return LRESULT(HTCLIENT as isize);
    };
    let x = lparam.0 as i16 as i32;
    let y = (lparam.0 >> 16) as i16 as i32;
    if x < area.left || x >= area.right || y < area.top || y >= area.bottom {
        return LRESULT(HTTRANSPARENT as isize);
    }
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

pub(super) unsafe fn erase(hwnd: HWND, dc: HDC) {
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 1,
            biHeight: -1,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let transparent_pixel = 0u32;
    // Clear the native backing surface without adding color beneath the WebView's alpha.
    StretchDIBits(
        dc,
        0,
        0,
        client.right,
        client.bottom,
        0,
        0,
        1,
        1,
        Some((&transparent_pixel as *const u32).cast()),
        &info,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}

pub(super) unsafe fn toolbar_anchor(app: &App) -> (POINT, TRACK_POPUP_MENU_FLAGS) {
    let rect = content_bounds(app.hwnd).unwrap_or_default();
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
