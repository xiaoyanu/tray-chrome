use super::*;
use std::cell::Cell;

pub const EDGE: i32 = 6;
pub const WINDOW_GUTTER: i32 = 44;
pub const NAV: i32 = 50;
pub const TABS: i32 = 36;
pub const FIND_ROW: i32 = 42;
pub const STATUS: i32 = 24;
pub const PAGE_RADIUS: i32 = 8;
const MORE_SHIFT: i32 = 4;

pub(super) struct Bands {
    pub content: RECT,
    pub page: RECT,
    pub radius: i32,
    pub sheet: Option<RECT>,
    pub more_region: Option<RECT>,
    pub status: Option<RECT>,
    pub dpi: i32,
}

impl Bands {
    pub fn new(app: &App, client: RECT, dpi: i32, caption: &str) -> Self {
        let scale = |value| physical(value, dpi);
        let content = inset(client, scale(WINDOW_GUTTER));
        let radius = scale(i32::from(app.preferences.corner_radius())).min(
            (content.right - content.left)
                .min(content.bottom - content.top)
                .max(0)
                / 2,
        );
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
        let more = app.more_sheet();
        let sheet = if more || app.sheet_open() {
            let (width, height) =
                if let Some(entries) = app.bookmark_sheet.as_ref().and_then(Value::as_array) {
                    (324, scale(96 + 36 * entries.len().clamp(1, 6) as i32))
                } else if more {
                    let measured = (app.more_height * f64::from(dpi) / 96.0).ceil() as i32;
                    (324, measured.max(1))
                } else {
                    (260, scale(80))
                };
            let inset = scale(5);
            let available = (bottom - top - inset * 2).max(0);
            let height = height.min(available);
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
        let more_region = sheet.filter(|_| more).map(|rect| {
            let shift = scale(MORE_SHIFT);
            RECT {
                top: rect.top - shift,
                bottom: rect.bottom + shift,
                ..rect
            }
        });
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
            more_region,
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
    corners: Cell<Option<[HWND; 4]>>,
    corner_pixels: Cell<Option<(i32, bool)>>,
}

impl PageHost {
    pub unsafe fn new(parent: HWND, instance: HINSTANCE) -> Result<Self> {
        let hwnd = CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            w!("Static"),
            w!(""),
            WS_CHILD | WS_CLIPCHILDREN,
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
            corners: Cell::new(None),
            corner_pixels: Cell::new(None),
        })
    }

    pub unsafe fn layout(&self, client: RECT, clip: Option<PageClip>, radius: i32, dark: bool) {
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
        let outline = clip.filter(|_| radius > 0);
        if let Some(clip) = outline {
            if let Err(error) = self.layout_corners(clip.page, radius, dark) {
                diagnostics::write(format_args!("Unable to draw page corners: {error}"));
                self.hide_corners();
            }
        } else {
            self.hide_corners();
        }
        self.layout.set(Some((client, clip)));
    }

    unsafe fn hide_corners(&self) {
        for hwnd in self.corners.get().into_iter().flatten() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }

    unsafe fn layout_corners(&self, page: RECT, radius: i32, dark: bool) -> Result<()> {
        let radius = radius.min((page.right - page.left).min(page.bottom - page.top) / 2);
        if radius <= 0 {
            self.hide_corners();
            return Ok(());
        }
        let windows = match self.corners.get() {
            Some(windows) => windows,
            None => {
                let mut windows = [HWND::default(); 4];
                for index in 0..windows.len() {
                    let result = CreateWindowExW(
                        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
                        w!("Static"),
                        w!(""),
                        WS_CHILD,
                        0,
                        0,
                        radius,
                        radius,
                        Some(self.hwnd),
                        None,
                        None,
                        None,
                    );
                    match result {
                        Ok(hwnd) => windows[index] = hwnd,
                        Err(error) => {
                            for hwnd in &windows[..index] {
                                let _ = DestroyWindow(*hwnd);
                            }
                            return Err(error);
                        }
                    }
                }
                self.corners.set(Some(windows));
                windows
            }
        };
        if self.corner_pixels.get() != Some((radius, dark)) {
            draw_page_corners(windows, radius, dark)?;
            self.corner_pixels.set(Some((radius, dark)));
        }
        for (index, hwnd) in windows.into_iter().enumerate() {
            let x = if index % 2 == 0 {
                page.left
            } else {
                page.right - radius
            };
            let y = if index < 2 {
                page.top
            } else {
                page.bottom - radius
            };
            // WebView2 can insert a native tab above these children.
            SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        Ok(())
    }
}

unsafe fn draw_page_corners(windows: [HWND; 4], radius: i32, dark: bool) -> Result<()> {
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: radius,
        biHeight: -radius,
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let dc = CreateCompatibleDC(None);
    if dc.is_invalid() {
        return Err(Error::from_thread());
    }
    let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(bitmap) => bitmap,
        Err(error) => {
            let _ = DeleteDC(dc);
            return Err(error);
        }
    };
    let previous = SelectObject(dc, bitmap.into());
    let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (radius * radius) as usize);
    let size = SIZE {
        cx: radius,
        cy: radius,
    };
    let origin = POINT::default();
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
        ..Default::default()
    };
    let result = (|| {
        for (index, hwnd) in windows.into_iter().enumerate() {
            for y in 0..radius {
                for x in 0..radius {
                    let cx = if index % 2 == 0 { radius - x } else { x + 1 };
                    let cy = if index < 2 { radius - y } else { y + 1 };
                    let distance = (f64::from(cx) - 0.5).hypot(f64::from(cy) - 0.5);
                    let alpha = ((distance - f64::from(radius) + 0.5).clamp(0.0, 1.0) * 255.0)
                        .round() as u32;
                    // Match --chrome and premultiply the color for UpdateLayeredWindow.
                    let [red, green, blue] = if dark { [27, 32, 41] } else { [240, 243, 246] };
                    let channel = |color| (color * alpha + 127) / 255;
                    pixels[(y * radius + x) as usize] =
                        alpha << 24 | channel(red) << 16 | channel(green) << 8 | channel(blue);
                }
            }
            UpdateLayeredWindow(
                hwnd,
                None,
                None,
                Some(&size),
                Some(dc),
                Some(&origin),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
        }
        Ok(())
    })();
    let _ = SelectObject(dc, previous);
    let _ = DeleteDC(dc);
    let _ = DeleteObject(bitmap.into());
    result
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
    if IsZoomed(hwnd).as_bool() {
        return LRESULT(HTCLIENT as isize);
    }
    let Ok(area) = content_bounds(hwnd) else {
        return LRESULT(HTCLIENT as isize);
    };
    let x = lparam.0 as i16 as i32;
    let y = (lparam.0 >> 16) as i16 as i32;
    if x < area.left || x >= area.right || y < area.top || y >= area.bottom {
        return LRESULT(HTCLIENT as isize);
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
