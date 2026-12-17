use super::*;
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use tauri::{
    webview::NewWindowResponse, Manager, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

use windows::{
    core::BOOL,
    Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED},
};

pub(super) const ESCAPE_HOTKEY: i32 = 0x5452;
pub(super) const CLOSE_TIMER: usize = 96;
pub(super) const REQUEST: u32 = WM_APP + 43;
const LABEL_PREFIX: &str = "tray-menu-";
const CLASS: &str = "TrayChromeRustTrayMenu";
const SHADOW_MARGIN: f64 = 12.0;

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Item {
    Command {
        id: usize,
        label: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        mnemonic: Option<char>,
        #[serde(skip_serializing_if = "Option::is_none")]
        checked: Option<bool>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        bookmark: bool,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        disabled: bool,
    },
    Submenu {
        label: String,
        items: Vec<Item>,
    },
    Separator,
}

impl Item {
    pub(super) fn command(label: impl Into<String>, id: usize) -> Self {
        Self::Command {
            id,
            label: label.into(),
            mnemonic: None,
            checked: None,
            bookmark: false,
            disabled: id == 0,
        }
    }

    pub(super) fn with_mnemonic(mut self, key: char) -> Self {
        if let Self::Command { mnemonic, .. } = &mut self {
            *mnemonic = Some(key);
        }
        self
    }

    pub(super) fn with_check(mut self, value: bool) -> Self {
        if let Self::Command { checked, .. } = &mut self {
            *checked = Some(value);
        }
        self
    }

    pub(super) fn bookmark(label: String, id: usize, editable: bool) -> Self {
        Self::Command {
            id,
            label,
            mnemonic: None,
            checked: None,
            bookmark: editable,
            disabled: false,
        }
    }

    fn accepts(&self, selected: usize, operation: library::BookmarkOperation) -> bool {
        match self {
            Self::Command {
                id,
                bookmark,
                disabled,
                ..
            } => {
                !disabled
                    && *id == selected
                    && (*bookmark || matches!(operation, library::BookmarkOperation::Open))
            }
            Self::Submenu { items, .. } => {
                items.iter().any(|item| item.accepts(selected, operation))
            }
            Self::Separator => false,
        }
    }
}

pub(super) struct Anchor {
    pub point: POINT,
    pub above: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Menu {
    Tray,
    Proxy,
    Tab,
    History { forward: bool },
}

impl Menu {
    fn name(self) -> &'static str {
        match self {
            Self::Tray => "托盘菜单",
            Self::Proxy => "代理",
            Self::Tab => "标签页菜单",
            Self::History { forward: false } => "后退历史",
            Self::History { forward: true } => "前进历史",
        }
    }
}

struct Host {
    owner: HWND,
    window: WebviewWindow,
    hwnd: HWND,
    layered: bool,
    mouse_hook: Cell<Option<HHOOK>>,
    escape_hotkey: Cell<bool>,
}

impl Host {
    unsafe fn start_input(&self) {
        if self.layered && self.mouse_hook.get().is_none() {
            match install_mouse_hook() {
                Ok(hook) => self.mouse_hook.set(Some(hook)),
                Err(error) => diagnostics::write(format_args!(
                    "Unable to install tray menu mouse hook: {error}"
                )),
            }
        }
        if !self.escape_hotkey.get() {
            self.escape_hotkey.set(
                RegisterHotKey(
                    Some(self.owner),
                    ESCAPE_HOTKEY,
                    MOD_NOREPEAT,
                    u32::from(VK_ESCAPE.0),
                )
                .is_ok(),
            );
        }
    }

    unsafe fn unregister_escape(&self) {
        if self.escape_hotkey.replace(false) {
            let _ = UnregisterHotKey(Some(self.owner), ESCAPE_HOTKEY);
        }
    }

    unsafe fn stop_input(&self) {
        if let Some(hook) = self.mouse_hook.take() {
            let _ = UnhookWindowsHookEx(hook);
        }
        self.unregister_escape();
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        unsafe { self.stop_input() };
    }
}

struct HitRegion {
    hwnd: HWND,
    work: RECT,
    region: HRGN,
}

impl Drop for HitRegion {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.region.into());
        }
    }
}

#[derive(Deserialize)]
pub(super) struct MenuRect {
    bounds: [f64; 4],
    interactive: bool,
}

struct Session {
    generation: u32,
    menu: Menu,
    items: Vec<Item>,
    select: Box<dyn FnOnce(usize, library::BookmarkOperation)>,
    anchor: POINT,
    above: Option<bool>,
    work: RECT,
    scale: f64,
    dark: bool,
    animation: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Request {
    Ready,
    Layout {
        generation: u32,
        rects: Vec<MenuRect>,
    },
    Closed {
        generation: u32,
    },
    Dismiss {
        generation: u32,
    },
    Select {
        generation: u32,
        id: usize,
        operation: library::BookmarkOperation,
    },
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static HOST_GENERATION: Cell<u32> = const { Cell::new(0) };
    static READY: Cell<bool> = const { Cell::new(false) };
    static CREATING: Cell<bool> = const { Cell::new(false) };
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    static CLOSING: Cell<Option<(u32, Instant)>> = const { Cell::new(None) };
    static HIT_REGION: RefCell<Option<HitRegion>> = const { RefCell::new(None) };
    static NEXT_SESSION: Cell<u32> = const { Cell::new(0) };
    static INBOX: RefCell<Vec<(u32, Request)>> = const { RefCell::new(Vec::new()) };
}

pub(super) unsafe fn open(
    owner: HWND,
    menu: Menu,
    anchor: Option<Anchor>,
    items: Vec<Item>,
    select: impl FnOnce(usize, library::BookmarkOperation) + 'static,
) {
    if matches!(menu, Menu::Tray) {
        dismiss_tab_menus();
    }
    if current_generation().is_some() {
        focus_webview();
        return;
    }
    finish_close(owner);
    let Some((dark, animation)) = APP.with(|state| {
        state
            .borrow()
            .as_ref()
            .map(|app| (app.preferences.dark_theme, app.animations_enabled()))
    }) else {
        return;
    };
    let (anchor, above) = if let Some(anchor) = anchor {
        (anchor.point, Some(anchor.above))
    } else {
        let mut cursor = POINT::default();
        if GetCursorPos(&mut cursor).is_err() {
            return;
        }
        (cursor, None)
    };
    let (work, dpi) = startup_screen(Some((anchor.x, anchor.y)));
    if work.right <= work.left || work.bottom <= work.top {
        return;
    }
    let generation = NEXT_SESSION.get().wrapping_add(1);
    NEXT_SESSION.set(generation);
    SESSION.set(Some(Session {
        generation,
        menu,
        items,
        select: Box::new(select),
        anchor,
        above,
        work,
        scale: f64::from(dpi) / 96.0,
        dark,
        animation,
    }));
    prepare(owner);
}

pub(super) unsafe fn prepare(owner: HWND) {
    if !SESSION.with(|session| session.borrow().is_some()) {
        return;
    }
    if HOST.with(|host| host.borrow().is_some()) {
        present();
        return;
    }
    let Some((app, environment, profile, dark)) = APP.with(|state| {
        let state = state.borrow();
        // Restart takes the old environment. finish_begin retries pending menus once
        // the new environment is installed.
        let app = state.as_ref()?;
        Some((
            app.chrome.window.app_handle().clone(),
            app.environment.clone()?,
            app.profile.clone(),
            app.preferences.dark_theme,
        ))
    }) else {
        return;
    };
    if CREATING.replace(true) {
        return;
    }
    READY.set(false);
    let host_generation = HOST_GENERATION.get();
    let label = format!("{LABEL_PREFIX}{host_generation}");
    let result = WebviewWindowBuilder::new(&app, label, WebviewUrl::App("tray.html".into()))
        .title("TrayChrome 托盘菜单")
        .theme(chrome::window_theme(dark))
        .window_classname(CLASS)
        .owner_raw(owner)
        .inner_size(1.0, 1.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .visible(false)
        .with_environment(environment)
        .data_directory(profile)
        .incognito(true)
        .browser_accelerator_keys(false)
        .disable_drag_drop_handler()
        .devtools(false)
        .on_navigation(|url| {
            url.origin().ascii_serialization() == "http://tauri.localhost"
                && url.path() == "/tray.html"
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()
        .map_err(chrome::error)
        .and_then(|window| {
            mutate(|app| {
                let current_dark = app.preferences.dark_theme;
                if current_dark != dark {
                    page_display::set_webview_color_scheme(window.as_ref(), current_dark);
                }
                app.reapply_page_color_scheme();
            });
            let hwnd = window.hwnd().map_err(chrome::error)?;
            let disabled = BOOL(1);
            if let Err(error) = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&disabled as *const BOOL).cast(),
                std::mem::size_of::<BOOL>() as u32,
            ) {
                diagnostics::write(format_args!(
                    "Unable to disable tray window transitions: {error}"
                ));
            }
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            SetWindowLongW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
            let layered = match SetLayeredWindowAttributes(hwnd, COLORREF(0), u8::MAX, LWA_ALPHA) {
                Ok(()) => true,
                Err(error) => {
                    diagnostics::write(format_args!("Unable to make tray menu layered: {error}"));
                    false
                }
            };
            Ok(Host {
                owner,
                window,
                hwnd,
                layered,
                mouse_hook: Cell::new(None),
                escape_hotkey: Cell::new(false),
            })
        });
    CREATING.set(false);
    if host_generation != HOST_GENERATION.get() {
        if let Ok(host) = result {
            let _ = host.window.destroy();
        }
        prepare(owner);
        return;
    }
    let host = match result {
        Ok(host) => host,
        Err(error) => {
            hide();
            show_error(owner, &error);
            return;
        }
    };
    let owner = owner.0 as usize;
    let hwnd = host.hwnd.0 as usize;
    host.window.on_window_event(move |event| {
        let window = HWND(hwnd as *mut _);
        let dismiss = match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                true
            }
            WindowEvent::Focused(false) => unsafe {
                // WebView2 can report a queued focus loss after the tray window is foreground again.
                IsWindowVisible(window).as_bool()
                    && GetForegroundWindow() != window
                    && !pressing_tray_icon(HWND(owner as *mut _))
            },
            WindowEvent::Destroyed => {
                let destroyed = HOST.with(|host| {
                    let mut host = host.borrow_mut();
                    if host.as_ref().is_some_and(|host| host.hwnd == window) {
                        host.take()
                    } else {
                        None
                    }
                });
                if let Some(host) = destroyed {
                    HIT_REGION.take();
                    drop(host);
                    HOST_GENERATION.set(host_generation.wrapping_add(1));
                    READY.set(false);
                    SESSION.take();
                    finish_close(HWND(owner as *mut _));
                }
                false
            }
            _ => false,
        };
        if dismiss {
            if let Some(generation) = current_generation() {
                unsafe {
                    enqueue(
                        HWND(owner as *mut _),
                        host_generation,
                        Request::Dismiss { generation },
                    )
                };
            }
        }
    });
    HOST.set(Some(host));
    present();
}

fn current_generation() -> Option<u32> {
    SESSION.with(|session| session.borrow().as_ref().map(|session| session.generation))
}

pub(super) unsafe fn focus_webview() {
    if current_generation().is_none() {
        return;
    }
    if let Some((window, hwnd)) =
        HOST.with(|host| host.borrow().as_ref().map(|h| (h.window.clone(), h.hwnd)))
    {
        if IsWindowVisible(hwnd).as_bool() {
            if GetForegroundWindow() != hwnd {
                let _ = SetForegroundWindow(hwnd);
            }
            let _ = window.as_ref().set_focus();
        }
    }
}

unsafe fn pressing_tray_icon(owner: HWND) -> bool {
    if GetAsyncKeyState(VK_RBUTTON.0.into()) >= 0 {
        return false;
    }
    let icon = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: owner,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    let mut cursor = POINT::default();
    GetCursorPos(&mut cursor).is_ok()
        && Shell_NotifyIconGetRect(&icon).is_ok_and(|rect| PtInRect(&rect, cursor).as_bool())
}

pub(super) fn change_theme(dark: bool) {
    SESSION.with(|session| {
        if let Some(session) = session.borrow_mut().as_mut() {
            session.dark = dark;
        }
    });
    let window = HOST.with(|host| host.borrow().as_ref().map(|host| host.window.clone()));
    if let Some(window) = window {
        page_display::set_webview_color_scheme(window.as_ref(), dark);
        if READY.get() {
            let _ = window.eval(format!(
                "document.documentElement.classList.toggle('dark', {dark})"
            ));
        }
    }
}

pub(super) fn refresh_corners() {
    if !READY.get() || current_generation().is_none() {
        return;
    }
    let window = HOST.with(|host| host.borrow().as_ref().map(|host| host.window.clone()));
    if let Some(window) = window {
        if let Err(error) = window.eval(format!("setTrayRadius({})", corners::radius())) {
            diagnostics::write(format_args!("Unable to update tray menu corners: {error}"));
        }
    }
}

unsafe fn present() {
    if !READY.get() {
        return;
    }
    let Some((window, hwnd)) = HOST.with(|host| {
        host.borrow()
            .as_ref()
            .map(|host| (host.window.clone(), host.hwnd))
    }) else {
        return;
    };
    let Some((work, state)) = SESSION.with(|session| {
        let session = session.borrow();
        let Session {
            generation,
            menu,
            items,
            anchor,
            above,
            work,
            scale,
            dark,
            animation,
            ..
        } = session.as_ref()?;
        Some((
            *work,
            json!({
                "generation":generation, "name":menu.name(), "items":items,
                "radius":corners::radius(), "dark":dark,
                "above":above, "animation":animation,
                "x":f64::from(anchor.x - work.left) / scale,
                "y":f64::from(anchor.y - work.top) / scale,
            }),
        ))
    }) else {
        return;
    };
    let place = || {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            work.left,
            work.top,
            work.right - work.left,
            work.bottom - work.top,
            SWP_NOACTIVATE,
        )
    };
    let positioned = place().and_then(|()| {
        let mut bounds = RECT::default();
        GetWindowRect(hwnd, &mut bounds)?;
        // A move across monitors can resize the window while handling WM_DPICHANGED.
        if bounds != work {
            place()?;
        }
        Ok(())
    });
    if let Err(error) = positioned {
        diagnostics::write(format_args!("Unable to position tray menu: {error}"));
        hide();
        return;
    }
    if let Err(error) = window.eval(format!("renderTrayMenu({state})")) {
        diagnostics::write(format_args!("Unable to render tray menu: {error}"));
        hide();
    }
}

#[tauri::command]
pub(super) fn tray_menu_request(
    webview: Webview,
    request: Request,
) -> std::result::Result<(), String> {
    let host_generation = webview
        .label()
        .strip_prefix(LABEL_PREFIX)
        .filter(|_| webview.window().label() == webview.label())
        .and_then(|suffix| suffix.parse::<u32>().ok())
        .ok_or("Invalid tray menu webview")?;
    let owner = webview
        .get_window("main")
        .ok_or("Browser window unavailable")?
        .hwnd()
        .map_err(|error| error.to_string())?
        .0 as usize;
    webview
        .run_on_main_thread(move || unsafe {
            enqueue(HWND(owner as *mut _), host_generation, request)
        })
        .map_err(|error| error.to_string())
}

unsafe fn enqueue(owner: HWND, host_generation: u32, request: Request) {
    INBOX.with(|inbox| {
        let mut inbox = inbox.borrow_mut();
        let pending = inbox.is_empty();
        inbox.push((host_generation, request));
        if pending && PostMessageW(Some(owner), REQUEST, WPARAM(0), LPARAM(0)).is_err() {
            inbox.clear();
        }
    });
}

pub(super) unsafe fn dispatch(owner: HWND) {
    for (host_generation, request) in INBOX.with(RefCell::take) {
        if host_generation != HOST_GENERATION.get() {
            continue;
        }
        match request {
            Request::Ready => {
                READY.set(true);
                present();
            }
            Request::Layout { generation, rects } if current_generation() == Some(generation) => {
                layout(generation, rects)
            }
            Request::Closed { generation }
                if CLOSING
                    .get()
                    .is_some_and(|(closing, _)| closing == generation) =>
            {
                finish_close(owner)
            }
            Request::Dismiss { generation }
                if current_generation() == Some(generation) && !pressing_tray_icon(owner) =>
            {
                begin_close(owner);
            }
            Request::Select {
                generation,
                id,
                operation,
            } => {
                let allowed = SESSION.with(|session| {
                    session.borrow().as_ref().is_some_and(|session| {
                        session.generation == generation
                            && session.items.iter().any(|item| item.accepts(id, operation))
                    })
                });
                if allowed {
                    if let Some(session) = begin_close(owner) {
                        (session.select)(id, operation);
                    }
                }
            }
            _ => {}
        }
    }
}

unsafe fn layout(generation: u32, rects: Vec<MenuRect>) {
    let Some((scale, work)) = SESSION.with(|session| {
        let session = session.borrow();
        let session = session.as_ref()?;
        Some((session.scale, session.work))
    }) else {
        return;
    };
    let Some((window, hwnd)) =
        HOST.with_borrow(|host| host.as_ref().map(|h| (h.window.clone(), h.hwnd)))
    else {
        return;
    };
    let region = CreateRectRgn(0, 0, 0, 0);
    if region.is_invalid() {
        return;
    }
    let hit = HitRegion {
        hwnd,
        work,
        region: CreateRectRgn(0, 0, 0, 0),
    };
    let width = work.right - work.left;
    let height = work.bottom - work.top;
    let mut empty = true;
    for MenuRect {
        bounds: [left, top, right, bottom],
        interactive,
    } in rects.into_iter().take(40)
    {
        if right <= left || bottom <= top {
            continue;
        }
        if interactive && !hit.region.is_invalid() {
            let x = (left * scale).floor() as i32;
            let y = (top * scale).floor() as i32;
            let right = (right * scale).ceil() as i32;
            let bottom = (bottom * scale).ceil() as i32;
            let diameter = (2.0 * f64::from(corners::radius()) * scale).round() as i32;
            let diameter = diameter.min(right - x).min(bottom - y);
            let part = if diameter > 0 {
                CreateRoundRectRgn(x, y, right, bottom, diameter, diameter)
            } else {
                CreateRectRgn(x, y, right, bottom)
            };
            if !part.is_invalid() {
                CombineRgn(Some(hit.region), Some(hit.region), Some(part), RGN_OR);
                let _ = DeleteObject(part.into());
            }
        }
        let left = (((left - SHADOW_MARGIN) * scale).floor() as i32).clamp(0, width);
        let top = (((top - SHADOW_MARGIN) * scale).floor() as i32).clamp(0, height);
        let right = (((right + SHADOW_MARGIN) * scale).ceil() as i32).clamp(0, width);
        let bottom = (((bottom + SHADOW_MARGIN) * scale).ceil() as i32).clamp(0, height);
        if right <= left || bottom <= top {
            continue;
        }
        let part = CreateRectRgn(left, top, right, bottom);
        if !part.is_invalid() {
            empty &= CombineRgn(Some(region), Some(region), Some(part), RGN_OR) == RGN_ERROR;
            let _ = DeleteObject(part.into());
        }
    }
    if empty || SetWindowRgn(hwnd, Some(region), true) == 0 {
        let _ = DeleteObject(region.into());
        return;
    }
    let showing = !IsWindowVisible(hwnd).as_bool();
    if showing {
        set_click_through(hwnd, false);
    }
    let hooked = HOST.with_borrow(|host| {
        host.as_ref().is_some_and(|host| {
            if showing {
                // Escape stays available while the shadow passes clicks through the WebView.
                host.start_input();
            }
            host.mouse_hook.get().is_some()
        })
    });
    if hooked {
        HIT_REGION.set(Some(hit));
        let mut point = POINT::default();
        if GetPhysicalCursorPos(&mut point).is_ok() {
            update_hit_test(|| point);
        }
    }
    if showing {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = window.set_focus();
        focus_webview();
        if let Err(error) = window.eval(format!("showTrayMenu({generation})")) {
            diagnostics::write(format_args!("Unable to show tray menu: {error}"));
            hide();
        }
    }
}

unsafe fn install_mouse_hook() -> Result<HHOOK> {
    let module = HINSTANCE(GetModuleHandleW(None)?.0);
    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_input), Some(module), 0)
}

unsafe extern "system" fn mouse_input(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && data.0 != 0
        && matches!(
            msg.0 as u32,
            WM_MOUSEMOVE
                | WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_MBUTTONDOWN
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
                | WM_XBUTTONDOWN
        )
    {
        update_hit_test(|| (*(data.0 as *const MSLLHOOKSTRUCT)).pt);
    }
    CallNextHookEx(None, code, msg, data)
}

unsafe fn update_hit_test(point: impl FnOnce() -> POINT) {
    let hit = HIT_REGION
        .try_with(|hit| {
            let hit = hit.try_borrow().ok()?;
            let hit = hit.as_ref()?;
            let point = point();
            let x = point.x.saturating_sub(hit.work.left);
            let y = point.y.saturating_sub(hit.work.top);
            Some((hit.hwnd, PtInRegion(hit.region, x, y).as_bool()))
        })
        .ok()
        .flatten();
    if let Some((hwnd, inside)) = hit {
        set_click_through(hwnd, !inside);
    }
}

unsafe fn set_click_through(hwnd: HWND, through: bool) {
    // The display region includes the CSS shadow. Only the rounded menu accepts input.
    let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
    let mask = WS_EX_TRANSPARENT.0 as i32;
    let next = if through { style | mask } else { style & !mask };
    if next != style {
        SetWindowLongW(hwnd, GWL_EXSTYLE, next);
    }
}

pub(super) unsafe fn escape(owner: HWND) {
    let foreground = GetForegroundWindow();
    let close = HOST.with_borrow(|host| {
        let Some(host) = host.as_ref() else {
            return false;
        };
        if host.hwnd == foreground {
            return true;
        }
        // This Escape is already consumed. Release the shortcut for the foreground app.
        host.unregister_escape();
        false
    });
    if close {
        begin_close(owner);
    }
}

unsafe fn begin_close(owner: HWND) -> Option<Session> {
    let session = SESSION.take()?;
    if !session.animation {
        hide_window();
        return Some(session);
    }
    HIT_REGION.take();
    let host = HOST.with_borrow(|host| host.as_ref().map(|h| (h.window.clone(), h.hwnd)));
    if let Some((window, hwnd)) = host.filter(|(_, hwnd)| IsWindowVisible(*hwnd).as_bool()) {
        set_click_through(hwnd, true);
        stop_input();
        if SetTimer(Some(owner), CLOSE_TIMER, 250, None) != 0 {
            let generation = session.generation;
            CLOSING.set(Some((
                generation,
                Instant::now() + Duration::from_millis(240),
            )));
            match window.eval(format!("closeTrayMenu({generation})")) {
                Ok(()) => return Some(session),
                Err(error) => {
                    diagnostics::write(format_args!("Unable to close tray menu: {error}"))
                }
            }
            finish_close(owner);
            return Some(session);
        }
    }
    hide_window();
    Some(session)
}

pub(super) unsafe fn close_timeout(owner: HWND) {
    if CLOSING
        .get()
        .is_some_and(|(_, deadline)| Instant::now() >= deadline)
    {
        finish_close(owner);
    }
}

unsafe fn finish_close(owner: HWND) {
    if CLOSING.take().is_some() {
        let _ = KillTimer(Some(owner), CLOSE_TIMER);
        hide_window();
    }
}

unsafe fn stop_input() {
    HIT_REGION.take();
    HOST.with_borrow(|host| {
        if let Some(host) = host {
            host.stop_input();
        }
    });
}

unsafe fn hide_window() {
    stop_input();
    if let Some((window, hwnd)) = HOST.with(|host| {
        host.borrow()
            .as_ref()
            .map(|host| (host.window.clone(), host.hwnd))
    }) {
        let _ = ShowWindow(hwnd, SW_HIDE);
        if let Err(error) = window.eval("window.renderTrayMenu?.(null)") {
            diagnostics::write(format_args!("Unable to clear tray menu: {error}"));
        }
    }
}

unsafe fn hide() {
    if SESSION.take().is_some() {
        hide_window();
    } else {
        stop_input();
    }
}

pub(super) unsafe fn dismiss_tab_menus() {
    if SESSION.with_borrow(|session| {
        session
            .as_ref()
            .is_some_and(|session| matches!(session.menu, Menu::Tab | Menu::History { .. }))
    }) {
        hide();
    }
}

pub(super) unsafe fn dismiss_for_privacy(owner: HWND) {
    finish_close(owner);
    hide();
}

pub(super) unsafe fn dismiss() {
    hide();
}

pub(super) unsafe fn close(owner: HWND) {
    HOST_GENERATION.set(HOST_GENERATION.get().wrapping_add(1));
    finish_close(owner);
    hide();
    READY.set(false);
    if let Some(host) = HOST.take() {
        let _ = host.window.destroy();
    }
}
