use super::*;
use std::{cell::Cell, time::Instant};

pub(super) mod passthrough;

pub(super) const BEGIN: u32 = WM_APP + 20;

thread_local! {
    static EXTERNAL_CLICK: Cell<Option<(usize, Instant)>> = const { Cell::new(None) };
}

pub(super) fn take_external_click(tab: usize) -> bool {
    EXTERNAL_CLICK.with(|click| {
        let matches = click
            .get()
            .is_some_and(|(id, at)| id == tab && at.elapsed().as_millis() < 500);
        if matches {
            click.set(None);
        }
        matches
    })
}

pub(super) fn clear_external_click() {
    EXTERNAL_CLICK.with(|click| click.set(None));
}

fn mouse_hook_should_run(visible: bool, locked: bool, privacy_locked: bool) -> bool {
    visible && (!locked || privacy_locked)
}

fn custom_mouse_actions_allowed(visible: bool, locked: bool, privacy_locked: bool) -> bool {
    visible && !locked && !privacy_locked
}

fn clean_drag_allowed(clean: bool, visible: bool, locked: bool, privacy_locked: bool) -> bool {
    clean && visible && !locked && !privacy_locked
}

#[derive(Default)]
pub(super) struct Mouse {
    hook: Option<HHOOK>,
    from: Option<(POINT, RECT)>,
}

impl Mouse {
    pub(super) unsafe fn stop(&mut self) {
        EXTERNAL_CLICK.with(|click| click.set(None));
        if let Some(hook) = self.hook.take() {
            let _ = UnhookWindowsHookEx(hook);
        }
        if self.from.take().is_some() {
            let _ = ReleaseCapture();
        }
    }
}

impl App {
    pub(super) unsafe fn sync_mouse_hook(&mut self) {
        if mouse_hook_should_run(self.visible, self.locked, self.privacy_locked) {
            if self.mouse.hook.is_none() {
                passthrough::Target::Browser.seed_buttons();
                self.mouse.hook =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(window_mouse), Some(self.instance), 0).ok();
            }
            if (self.privacy_locked || !self.clean) && self.mouse.from.is_some() {
                self.end_clean_drag();
            }
        } else {
            self.mouse.stop();
        }
    }

    pub(super) unsafe fn begin_clean_drag(&mut self, coords: LPARAM) {
        if !clean_drag_allowed(self.clean, self.visible, self.locked, self.privacy_locked) {
            return;
        }
        let mut rect = RECT::default();
        if GetWindowRect(self.hwnd, &mut rect).is_ok() {
            let point = POINT {
                x: coords.0 as i16 as i32,
                y: (coords.0 >> 16) as i16 as i32,
            };
            self.mouse.from = Some((point, rect));
            let _ = SetForegroundWindow(self.hwnd);
            SetCapture(self.hwnd);
        }
    }

    pub(super) unsafe fn move_clean_drag(&mut self) {
        let Some((origin, rect)) = self.mouse.from else {
            return;
        };
        let mut cursor = POINT::default();
        if GetCursorPos(&mut cursor).is_ok() {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                rect.left + cursor.x - origin.x,
                rect.top + cursor.y - origin.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            self.on_move();
            self.remember_bounds();
            instances::schedule(self.hwnd);
        }
    }

    pub(super) unsafe fn end_clean_drag(&mut self) {
        self.mouse.from = None;
        if GetCapture() == self.hwnd {
            let _ = ReleaseCapture();
        }
    }
}

pub(super) fn moving() -> bool {
    APP.with(|state| {
        state
            .try_borrow()
            .ok()
            .and_then(|s| s.as_ref().map(|app| app.mouse.from.is_some()))
            .unwrap_or(false)
    })
}

unsafe extern "system" fn window_mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code != HC_ACTION as i32 {
        return CallNextHookEx(None, code, message, data);
    }

    let event = message.0 as u32;
    passthrough::mouse_input(passthrough::Target::Browser, event, data);
    let button_down = matches!(event, WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN);
    if button_down {
        EXTERNAL_CLICK.with(|click| click.set(None));
    }
    let start_drag = event == WM_LBUTTONDOWN && GetAsyncKeyState(VK_MENU.0.into()) < 0;
    let open_external = event == WM_LBUTTONUP
        && GetAsyncKeyState(VK_CONTROL.0.into()) < 0
        && GetAsyncKeyState(VK_SHIFT.0.into()) < 0
        && GetAsyncKeyState(VK_MENU.0.into()) >= 0;
    if button_down || open_external {
        let point = (*(data.0 as *const MSLLHOOKSTRUCT)).pt;
        let main = APP.with(|state| {
            let state = state.try_borrow().ok()?;
            let app = state.as_ref().filter(|app| {
                custom_mouse_actions_allowed(app.visible, app.locked, app.privacy_locked)
            })?;
            let dismiss_sheet = button_down && app.sheet_open();
            if !start_drag && !open_external && !dismiss_sheet {
                return None;
            }
            let hit = WindowFromPoint(point);
            if hit != app.hwnd && !IsChild(app.hwnd, hit).as_bool() {
                return None;
            }
            if dismiss_sheet && !app.chrome.contains(hit) {
                let _ = PostMessageW(Some(app.hwnd), chrome::PAGE_CLICKED, WPARAM(0), LPARAM(0));
            }
            Some((app.hwnd, app.clean, app.active_tab_id()))
        });
        if let Some((hwnd, clean, tab)) = main {
            if open_external {
                if let Some(id) = tab {
                    // WebView2 can report the popup after the modifier keys have been released.
                    EXTERNAL_CLICK.with(|click| click.set(Some((id, Instant::now()))));
                }
            } else if start_drag && clean {
                let packed = (point.x as u16 as u32) | (u32::from(point.y as u16) << 16);
                if PostMessageW(Some(hwnd), BEGIN, WPARAM(0), LPARAM(packed as isize)).is_ok() {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, message, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_lock_keeps_hook_running_but_disables_custom_mouse_actions() {
        assert!(mouse_hook_should_run(true, false, false));
        assert!(!mouse_hook_should_run(true, true, false));
        assert!(mouse_hook_should_run(true, true, true));
        assert!(!mouse_hook_should_run(false, false, true));

        assert!(!custom_mouse_actions_allowed(true, false, true));
        assert!(!clean_drag_allowed(true, true, false, true));
        assert!(clean_drag_allowed(true, true, false, false));
    }
}
