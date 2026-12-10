use super::*;
use std::thread::LocalKey;

const RELEASED: u32 = WM_APP + 106;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::window_mouse) enum Target {
    Browser,
    Manager,
}

struct Surface {
    hwnd: HWND,
    target: Target,
    gutter: i32,
    outline: Option<Outline>,
    transparent: bool,
    locked: bool,
}

#[derive(Clone, Copy)]
struct Outline {
    rect: RECT,
    dpi: u32,
}

thread_local! {
    static SURFACES: RefCell<Vec<Surface>> = const { RefCell::new(Vec::new()) };
    static MANAGER_HOOK: Cell<Option<HHOOK>> = const { Cell::new(None) };
    static BROWSER_BUTTONS: Cell<u8> = const { Cell::new(0) };
    static MANAGER_BUTTONS: Cell<u8> = const { Cell::new(0) };
}

impl Target {
    fn buttons(self) -> &'static LocalKey<Cell<u8>> {
        match self {
            Self::Browser => &BROWSER_BUTTONS,
            Self::Manager => &MANAGER_BUTTONS,
        }
    }

    pub(in crate::window_mouse) unsafe fn seed_buttons(self) {
        let (left, right) = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            (VK_RBUTTON, VK_LBUTTON)
        } else {
            (VK_LBUTTON, VK_RBUTTON)
        };
        let mut pressed = 0;
        for (index, key) in [left, right, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .into_iter()
            .enumerate()
        {
            if GetAsyncKeyState(key.0.into()) < 0 {
                pressed |= 1 << index;
            }
        }
        self.buttons().set(pressed);
    }
}

impl Outline {
    fn contains(self, point: POINT, radius: u8) -> bool {
        let RECT {
            left,
            top,
            right,
            bottom,
        } = self.rect;
        if point.x < left || point.x >= right || point.y < top || point.y >= bottom {
            return false;
        }
        let half_width = f64::from(right - left) / 2.0;
        let half_height = f64::from(bottom - top) / 2.0;
        let radius = (f64::from(radius) * f64::from(self.dpi) / 96.0)
            .min(half_width)
            .min(half_height);
        let dx =
            ((f64::from(point.x - left) + 0.5 - half_width).abs() - (half_width - radius)).max(0.0);
        let dy = ((f64::from(point.y - top) + 0.5 - half_height).abs() - (half_height - radius))
            .max(0.0);
        dx * dx + dy * dy <= radius * radius
    }
}

pub(crate) unsafe fn attach_browser(hwnd: HWND) -> Result<()> {
    Target::Browser.seed_buttons();
    attach(hwnd, Target::Browser, ui::WINDOW_GUTTER)
}

pub(crate) unsafe fn attach_manager(hwnd: HWND, gutter: i32) -> Result<()> {
    let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
    SetWindowLongW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
    SetLayeredWindowAttributes(hwnd, COLORREF(0), u8::MAX, LWA_ALPHA)?;
    attach(hwnd, Target::Manager, gutter)?;
    if MANAGER_HOOK.get().is_none() {
        Target::Manager.seed_buttons();
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(manager_mouse), Some(module), 0)?;
        MANAGER_HOOK.set(Some(hook));
    }
    Ok(())
}

unsafe fn attach(hwnd: HWND, target: Target, gutter: i32) -> Result<()> {
    if !SetWindowSubclass(hwnd, Some(surface_proc), 1, 0).as_bool() {
        return Err(Error::from_thread());
    }
    SURFACES.with_borrow_mut(|surfaces| {
        surfaces.push(Surface {
            hwnd,
            target,
            gutter,
            outline: None,
            transparent: false,
            locked: false,
        });
    });
    refresh_outline(hwnd);
    Ok(())
}

pub(crate) unsafe fn set_browser_locked(locked: bool) {
    SURFACES.with_borrow_mut(|surfaces| {
        if let Some(browser) = surfaces.iter_mut().find(|s| s.target == Target::Browser) {
            browser.locked = locked;
        }
    });
    // Window lock is an explicit command. It also works when the browser hook is stopped.
    update_transparency(Target::Browser, cursor());
}

pub(crate) unsafe fn refresh_browser_at_cursor() {
    Target::Browser.seed_buttons();
    update_transparency(Target::Browser, cursor());
}

pub(crate) unsafe fn refresh_radius() {
    for target in [Target::Browser, Target::Manager] {
        refresh_cursor(target);
    }
}

unsafe fn refresh_cursor(target: Target) {
    if target.buttons().get() == 0 {
        if let Some(point) = cursor() {
            update_transparency(target, Some(point));
        }
    }
}

unsafe fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    GetPhysicalCursorPos(&mut point).ok().map(|()| point)
}

unsafe fn update_transparency(target: Target, point: Option<POINT>) {
    let radius = corners::radius();
    let changed: Vec<_> = SURFACES.with_borrow_mut(|surfaces| {
        surfaces
            .iter_mut()
            .filter(|surface| surface.target == target)
            .filter_map(|surface| {
                let transparent = transparent_at(surface.locked, surface.outline, point, radius);
                if surface.transparent == transparent {
                    return None;
                }
                surface.transparent = transparent;
                Some((surface.hwnd, transparent))
            })
            .collect()
    });
    for (hwnd, transparent) in changed {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let mask = WS_EX_TRANSPARENT.0 as i32;
        let next = if transparent {
            style | mask
        } else {
            style & !mask
        };
        if next != style {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next);
        }
    }
}

fn transparent_at(
    locked: bool,
    outline: Option<Outline>,
    point: Option<POINT>,
    radius: u8,
) -> bool {
    locked
        || outline
            .zip(point)
            .is_some_and(|(outline, point)| !outline.contains(point, radius))
}

unsafe fn refresh_outline(hwnd: HWND) {
    let Some((target, gutter)) = SURFACES.with_borrow(|surfaces| {
        surfaces
            .iter()
            .find(|s| s.hwnd == hwnd)
            .map(|s| (s.target, s.gutter))
    }) else {
        return;
    };
    let outline = if IsWindowVisible(hwnd).as_bool()
        && !IsIconic(hwnd).as_bool()
        && !IsZoomed(hwnd).as_bool()
    {
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        if GetClientRect(hwnd, &mut rect).is_ok() && ClientToScreen(hwnd, &mut origin).as_bool() {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let padding = ui::physical(gutter, dpi as i32);
            Some(Outline {
                rect: RECT {
                    left: origin.x + padding,
                    top: origin.y + padding,
                    right: origin.x + rect.right - padding,
                    bottom: origin.y + rect.bottom - padding,
                },
                dpi,
            })
        } else {
            None
        }
    } else {
        None
    };
    SURFACES.with_borrow_mut(|surfaces| {
        if let Some(surface) = surfaces.iter_mut().find(|s| s.hwnd == hwnd) {
            surface.outline = outline;
        }
    });
    refresh_cursor(target);
}

unsafe extern "system" fn surface_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        WM_STYLECHANGING if wp.0 as i32 == GWL_EXSTYLE.0 => {
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            SURFACES.with_borrow(|surfaces| {
                if let Some(surface) = surfaces.iter().find(|s| s.hwnd == hwnd) {
                    // Tao rewrites the extended styles on show and maximize.
                    let style = &mut *(lp.0 as *mut STYLESTRUCT);
                    style.styleNew |= WS_EX_LAYERED.0;
                    if surface.transparent {
                        style.styleNew |= WS_EX_TRANSPARENT.0;
                    } else {
                        style.styleNew &= !WS_EX_TRANSPARENT.0;
                    }
                }
            });
            return result;
        }
        WM_SHOWWINDOW | WM_WINDOWPOSCHANGED | WM_SIZE | WM_DPICHANGED => {
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            refresh_outline(hwnd);
            return result;
        }
        RELEASED => {
            let target = SURFACES
                .with_borrow(|surfaces| surfaces.iter().find(|s| s.hwnd == hwnd).map(|s| s.target));
            if let Some(target) = target {
                refresh_cursor(target);
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            let any_manager = SURFACES.with_borrow_mut(|surfaces| {
                surfaces.retain(|s| s.hwnd != hwnd);
                surfaces.iter().any(|s| s.target == Target::Manager)
            });
            if !any_manager {
                if let Some(hook) = MANAGER_HOOK.take() {
                    let _ = UnhookWindowsHookEx(hook);
                }
            }
            let _ = RemoveWindowSubclass(hwnd, Some(surface_proc), id);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

pub(in crate::window_mouse) unsafe fn mouse_input(target: Target, message: u32, data: LPARAM) {
    let input = &*(data.0 as *const MSLLHOOKSTRUCT);
    let buttons = target.buttons();
    let held = buttons.get();
    match message {
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
            let next = held & !button(message, input.mouseData);
            buttons.set(next);
            if held != 0 && next == 0 {
                // Let the release reach the current window before switching hit testing.
                let window = SURFACES.with_borrow(|surfaces| {
                    surfaces.iter().find(|s| s.target == target).map(|s| s.hwnd)
                });
                if let Some(hwnd) = window {
                    let _ = PostMessageW(Some(hwnd), RELEASED, WPARAM(0), LPARAM(0));
                }
            }
        }
        WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_LBUTTONDOWN | WM_RBUTTONDOWN
        | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            buttons.set(held | button(message, input.mouseData));
            if held == 0 {
                update_transparency(target, Some(input.pt));
            }
        }
        _ => {}
    }
}

fn button(message: u32, data: u32) -> u8 {
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONUP => 1,
        WM_RBUTTONDOWN | WM_RBUTTONUP => 2,
        WM_MBUTTONDOWN | WM_MBUTTONUP => 4,
        WM_XBUTTONDOWN | WM_XBUTTONUP if data >> 16 == u32::from(XBUTTON1) => 8,
        WM_XBUTTONDOWN | WM_XBUTTONUP if data >> 16 == u32::from(XBUTTON2) => 16,
        _ => 0,
    }
}

unsafe extern "system" fn manager_mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        mouse_input(Target::Manager, wp.0 as u32, lp);
    }
    CallNextHookEx(None, code, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_outline_uses_physical_dpi_and_clamps_to_fit() {
        let rect = RECT {
            left: -120,
            top: 10,
            right: 80,
            bottom: 90,
        };
        let normal = Outline { rect, dpi: 96 };
        let scaled = Outline { rect, dpi: 144 };
        let corner = POINT { x: -111, y: 19 };
        assert!(normal.contains(corner, 24));
        assert!(!scaled.contains(corner, 24));
        assert!(scaled.contains(corner, 0));
        assert!(scaled.contains(POINT { x: -119, y: 50 }, 200));
        assert!(!scaled.contains(POINT { x: -121, y: 50 }, 0));
    }

    #[test]
    fn browser_shadow_gutter_remains_click_through() {
        let outline = Outline {
            rect: RECT {
                left: 44,
                top: 44,
                right: 356,
                bottom: 556,
            },
            dpi: 96,
        };

        assert!(transparent_at(
            false,
            Some(outline),
            Some(POINT { x: 10, y: 200 }),
            12
        ));
        assert!(!transparent_at(
            false,
            Some(outline),
            Some(POINT { x: 100, y: 100 }),
            12
        ));
        assert!(transparent_at(
            false,
            Some(outline),
            Some(POINT { x: 420, y: 200 }),
            12
        ));
    }
}
