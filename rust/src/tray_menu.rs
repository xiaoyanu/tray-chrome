use super::*;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use tauri::{
    webview::NewWindowResponse, Manager, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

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

struct Host {
    window: WebviewWindow,
    hwnd: HWND,
}

struct Session {
    generation: u32,
    items: Vec<Item>,
    select: Box<dyn FnOnce(usize, library::BookmarkOperation)>,
    anchor: POINT,
    above: Option<bool>,
    work: RECT,
    scale: f64,
    dark: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Request {
    Ready,
    Layout {
        generation: u32,
        rects: Vec<[f64; 4]>,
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
    static NEXT_SESSION: Cell<u32> = const { Cell::new(0) };
    static INBOX: RefCell<Vec<(u32, Request)>> = const { RefCell::new(Vec::new()) };
}

pub(super) unsafe fn open(
    owner: HWND,
    anchor: Option<Anchor>,
    items: Vec<Item>,
    select: impl FnOnce(usize, library::BookmarkOperation) + 'static,
) {
    if current_generation().is_some() {
        focus_webview();
        return;
    }
    let Some(dark) = APP.with(|state| {
        state
            .borrow()
            .as_ref()
            .map(|app| app.preferences.dark_theme)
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
        items,
        select: Box::new(select),
        anchor,
        above,
        work,
        scale: f64::from(dpi) / 96.0,
        dark,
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
    let Some((app, environment, profile)) = APP.with(|state| {
        let state = state.borrow();
        // Restart takes the old environment. finish_begin retries pending menus once
        // the new environment is installed.
        let app = state.as_ref()?;
        Some((
            app.chrome.window.app_handle().clone(),
            app.environment.clone()?,
            app.profile.clone(),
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
            let hwnd = window.hwnd().map_err(chrome::error)?;
            Ok(Host { window, hwnd })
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
                        host.take();
                        true
                    } else {
                        false
                    }
                });
                if destroyed {
                    HOST_GENERATION.set(host_generation.wrapping_add(1));
                    READY.set(false);
                    SESSION.take();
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
            items,
            anchor,
            above,
            work,
            scale,
            dark,
            ..
        } = session.as_ref()?;
        Some((
            *work,
            json!({
                "generation":generation, "items":items, "radius":corners::radius(), "dark":dark,
                "above":above,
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
                layout(rects)
            }
            Request::Dismiss { generation }
                if current_generation() == Some(generation) && !pressing_tray_icon(owner) =>
            {
                dismiss()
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
                    if let Some(session) = hide() {
                        (session.select)(id, operation);
                    }
                }
            }
            _ => {}
        }
    }
}

unsafe fn layout(rects: Vec<[f64; 4]>) {
    let Some((scale, width, height)) = SESSION.with(|session| {
        let session = session.borrow();
        let session = session.as_ref()?;
        Some((
            session.scale,
            session.work.right - session.work.left,
            session.work.bottom - session.work.top,
        ))
    }) else {
        return;
    };
    let Some((window, hwnd)) =
        HOST.with(|host| host.borrow().as_ref().map(|h| (h.window.clone(), h.hwnd)))
    else {
        return;
    };
    let region = CreateRectRgn(0, 0, 0, 0);
    if region.is_invalid() {
        return;
    }
    let mut empty = true;
    for [left, top, right, bottom] in rects.into_iter().take(40) {
        if right <= left || bottom <= top {
            continue;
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
    if !IsWindowVisible(hwnd).as_bool() {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = window.set_focus();
    }
}

unsafe fn hide() -> Option<Session> {
    let session = SESSION.take()?;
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
    Some(session)
}

pub(super) unsafe fn dismiss() {
    hide();
}

pub(super) unsafe fn close() {
    HOST_GENERATION.set(HOST_GENERATION.get().wrapping_add(1));
    dismiss();
    READY.set(false);
    if let Some(host) = HOST.take() {
        let _ = host.window.destroy();
    }
}
