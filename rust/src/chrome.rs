use super::*;
use serde::Deserialize;
use std::cell::Cell;
use std::time::{Duration, Instant};
use tauri::{
    webview::{NewWindowResponse, WebviewBuilder},
    PhysicalPosition, PhysicalSize, Theme, WebviewUrl,
};
use webview2_com::{ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::*};

pub(super) const INITIALIZE: u32 = WM_APP + 101;
pub(super) const REQUEST: u32 = WM_APP + 102;
pub(super) const EXIT_WINDOW: u32 = WM_APP + 104;
pub(super) const PAGE_FOCUSED: u32 = WM_APP + 103;
pub(super) const PAGE_CLICKED: u32 = WM_APP + 105;
pub(super) const MORE_CLOSE_TIMER: usize = 94;
pub(super) const SHEET_FRAME_TIMER: usize = 95;
const SHEET_DURATION: Duration = Duration::from_millis(150);

const LABEL: &str = "chrome";
const ORIGIN: &str = "http://tauri.localhost";

pub(super) struct Chrome {
    pub window: tauri::Window,
    view: Option<View>,
    address_focused: Cell<bool>,
    requested_focus: Cell<Option<&'static str>>,
}

pub(super) struct View {
    webview: tauri::Webview,
    controller: ICoreWebView2Controller,
    core: ICoreWebView2,
    container: HWND,
    ready: bool,
    visible: Cell<Option<bool>>,
    state: RefCell<Value>,
    region: Cell<Option<Region>>,
    sheet: Cell<Option<SheetFrame>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Region {
    size: RECT,
    page: Option<ui::PageClip>,
    sheet: Option<RECT>,
    status: Option<RECT>,
    dpi: i32,
}

#[derive(Clone, Copy)]
struct SheetFrame {
    kind: &'static str,
    target: RECT,
    current: RECT,
    transition: Option<(RECT, Instant)>,
}

thread_local! {
    static INBOX: RefCell<Vec<(String, Request)>> = const { RefCell::new(Vec::new()) };
    static NEXT_VIEW: Cell<usize> = const { Cell::new(0) };
    static CONTROLLER: RefCell<Option<ICoreWebView2Controller>> = const { RefCell::new(None) };
}

pub(super) fn error(error: tauri::Error) -> Error {
    Error::new(E_FAIL, error.to_string())
}

pub(super) fn window_theme(dark: bool) -> Option<Theme> {
    Some(if dark { Theme::Dark } else { Theme::Light })
}

impl Chrome {
    pub fn new(handle: &tauri::AppHandle, dark: bool) -> Result<Self> {
        let window = tauri::window::WindowBuilder::new(handle, "main")
            .title("TrayChrome")
            .theme(window_theme(dark))
            .window_classname(CLASS)
            .visible(false)
            .decorations(false)
            .transparent(true)
            .skip_taskbar(true)
            .shadow(false)
            .maximizable(false)
            .build()
            .map_err(error)?;
        Ok(Self {
            window,
            view: None,
            address_focused: Cell::new(false),
            requested_focus: Cell::new(None),
        })
    }

    pub fn hwnd(&self) -> Result<HWND> {
        self.window.hwnd().map_err(error)
    }

    pub unsafe fn create_view(
        window: tauri::Window,
        env: &ICoreWebView2Environment,
        profile: PathBuf,
    ) -> Result<View> {
        let hwnd = window.hwnd().map_err(error)?;
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client)?;
        let generation = NEXT_VIEW.get();
        NEXT_VIEW.set(generation.wrapping_add(1));
        let label = format!("{LABEL}-{generation}");
        let builder = WebviewBuilder::new(label, WebviewUrl::App("index.html".into()))
            .with_environment(env.clone())
            .data_directory(profile)
            .incognito(true)
            .focused(false)
            .browser_accelerator_keys(false)
            .disable_drag_drop_handler()
            .devtools(false)
            .transparent(true)
            .on_navigation(|url| {
                url.origin().ascii_serialization() == ORIGIN
                    && matches!(url.path(), "/" | "/index.html")
            })
            .on_new_window(|_, _| NewWindowResponse::Deny);
        let webview = window
            .add_child(
                builder,
                PhysicalPosition::new(0, 0),
                PhysicalSize::new(client.right as u32, client.bottom as u32),
            )
            .map_err(error)?;
        mutate(|app| app.reapply_page_color_scheme());
        let result = (|| {
            // The Tauri dispatcher executes with_webview immediately on its UI thread.
            webview
                .with_webview(|view| {
                    CONTROLLER.with(|slot| {
                        slot.replace(Some(view.controller()));
                    })
                })
                .map_err(error)?;
            let controller = CONTROLLER
                .with(|slot| slot.borrow_mut().take())
                .ok_or_else(|| Error::new(E_FAIL, "无法获取工具栏控制器"))?;
            let mut container = HWND::default();
            controller.ParentWindow(&mut container)?;
            let core = controller.CoreWebView2()?;
            let mut pid = 0;
            let _ = core.BrowserProcessId(&mut pid);
            instances::set_browser_pid(hwnd, pid);
            let settings = core.Settings()?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            browser::bind_shortcuts(&controller, hwnd)?;
            Ok(View {
                webview: webview.clone(),
                controller,
                core,
                container,
                ready: false,
                visible: Cell::new(None),
                state: RefCell::new(Value::Null),
                region: Cell::new(None),
                sheet: Cell::new(None),
            })
        })();
        if result.is_err() {
            let _ = webview.close();
        }
        result
    }

    pub fn install(&mut self, view: View) {
        self.view = Some(view);
    }

    pub fn change_theme(&self, dark: bool) {
        // Changing the native window theme makes Tao redraw the system title bar.
        if let Some(view) = &self.view {
            page_display::set_webview_color_scheme(&view.webview, dark);
        }
    }

    pub unsafe fn set_visible(&self, visible: bool) {
        if let Some(view) = &self.view {
            if view.visible.get() != Some(visible) && view.controller.SetIsVisible(visible).is_ok()
            {
                view.visible.set(Some(visible));
                if let Ok(webview) = windows::core::Interface::cast::<ICoreWebView2_19>(&view.core)
                {
                    let level = if visible {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    };
                    let _ = webview.SetMemoryUsageTargetLevel(level);
                }
            }
        }
    }

    pub unsafe fn on_move(&self) {
        if let Some(view) = &self.view {
            let _ = view.controller.NotifyParentWindowPositionChanged();
        }
    }

    pub fn close_view(&mut self) {
        if let Some(view) = self.view.take() {
            if let Err(error) = view.webview.close() {
                diagnostics::write(format_args!("Unable to close toolbar: {error}"));
            }
        }
        self.address_focused.set(false);
        self.cancel_focus();
    }

    pub fn cancel_focus(&self) {
        self.requested_focus.set(None);
    }

    pub unsafe fn has_focus(&self) -> bool {
        self.contains(GetFocus())
    }

    pub unsafe fn contains(&self, hwnd: HWND) -> bool {
        self.view
            .as_ref()
            .is_some_and(|view| hwnd == view.container || IsChild(view.container, hwnd).as_bool())
    }

    pub unsafe fn address_has_focus(&self) -> bool {
        self.address_focused.get() && self.has_focus()
    }

    pub unsafe fn focus(&self, id: &'static str) {
        self.requested_focus.set(Some(id));
        if let Some(view) = self.view.as_ref().filter(|view| view.ready) {
            let _ = view
                .controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            view.eval(&format!("focusChrome('{id}')"));
            self.cancel_focus();
        }
    }

    pub unsafe fn sheet_frame(
        &self,
        hwnd: HWND,
        kind: &'static str,
        target: Option<RECT>,
        animate: bool,
    ) -> Option<RECT> {
        let Some(view) = &self.view else {
            let _ = KillTimer(Some(hwnd), SHEET_FRAME_TIMER);
            return target;
        };
        let Some(target) = target else {
            view.sheet.set(None);
            let _ = KillTimer(Some(hwnd), SHEET_FRAME_TIMER);
            return None;
        };
        let previous = view.sheet.get();
        let now = Instant::now();
        let transition = previous
            .filter(|_| animate && view.ready)
            .and_then(|frame| {
                if frame.kind == kind && frame.target == target {
                    frame.transition
                } else if (frame.kind != kind || frame.transition.is_some())
                    && frame.current != target
                    && SetTimer(Some(hwnd), SHEET_FRAME_TIMER, 15, None) != 0
                {
                    Some((frame.current, now))
                } else {
                    None
                }
            });
        let mut frame = SheetFrame {
            kind,
            target,
            current: target,
            transition: None,
        };
        if let Some((from, start)) = transition {
            let progress = now.duration_since(start).as_secs_f64() / SHEET_DURATION.as_secs_f64();
            if progress < 1.0 {
                let eased = 1.0 - (1.0 - progress).powi(3);
                let edge =
                    |from: i32, to: i32| from + (f64::from(to - from) * eased).round() as i32;
                frame.current = RECT {
                    left: edge(from.left, target.left),
                    top: edge(from.top, target.top),
                    right: edge(from.right, target.right),
                    bottom: edge(from.bottom, target.bottom),
                };
                frame.transition = Some((from, start));
            }
        }
        if frame.transition.is_none() {
            let _ = KillTimer(Some(hwnd), SHEET_FRAME_TIMER);
        }
        view.sheet.set(Some(frame));
        Some(frame.current)
    }

    pub unsafe fn render(
        &self,
        client: RECT,
        bands: &ui::Bands,
        page: Option<ui::PageClip>,
        state: Value,
    ) {
        let Some(view) = &self.view else { return };
        let region = Region {
            size: client,
            page,
            sheet: bands.sheet,
            status: bands.status,
            dpi: bands.dpi,
        };
        if view.region.get() != Some(region) {
            if view.region.get().is_none_or(|old| old.size != client) {
                let width = client.right.max(1);
                let height = client.bottom.max(1);
                let _ = view.controller.SetBounds(RECT {
                    right: width,
                    bottom: height,
                    ..client
                });
                let _ = SetWindowPos(
                    view.container,
                    None,
                    0,
                    0,
                    width,
                    height,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            view.clip(region);
            view.region.set(Some(region));
        }
        // WebView2 can insert newly created tab children above the toolbar.
        let _ = SetWindowPos(
            view.container,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
        if view.ready && *view.state.borrow() != state {
            view.eval(&format!("renderChrome({state})"));
            view.state.replace(state);
        }
    }
}

impl View {
    fn eval(&self, script: &str) -> bool {
        // A manager window can pump native messages while Tauri holds its window registry.
        let completed = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
        if let Err(error) = unsafe { self.core.ExecuteScript(&HSTRING::from(script), &completed) } {
            diagnostics::write(format_args!("Unable to update toolbar: {error}"));
            return false;
        }
        true
    }

    unsafe fn clip(&self, region: Region) {
        // The shell and native page share one opening, so CSS still paints the rounded edge.
        let area = CreateRectRgnIndirect(&region.size);
        if area.is_invalid() {
            return;
        }
        if let Some(page) = region.page {
            let hole = page.region();
            if !hole.is_invalid() {
                CombineRgn(Some(area), Some(area), Some(hole), RGN_DIFF);
                let _ = DeleteObject(HGDIOBJ(hole.0));
            }
        }
        for rect in [region.sheet, region.status].into_iter().flatten() {
            let overlay = if Some(rect) == region.sheet {
                // Match the sheet's 12px rounded-lg radius.
                let diameter = ui::physical(24, region.dpi);
                CreateRoundRectRgn(
                    rect.left,
                    rect.top,
                    rect.right,
                    rect.bottom,
                    diameter,
                    diameter,
                )
            } else {
                CreateRectRgnIndirect(&rect)
            };
            if !overlay.is_invalid() {
                CombineRgn(Some(area), Some(area), Some(overlay), RGN_OR);
                let _ = DeleteObject(HGDIOBJ(overlay.0));
            }
        }
        if SetWindowRgn(self.container, Some(area), true) == 0 {
            let _ = DeleteObject(HGDIOBJ(area.0));
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Request {
    Ready,
    PrivacyUnlock {
        pin: String,
    },
    PrivacyHide,
    PrivacyRendered {
        epoch: u32,
    },
    MoreHeight {
        height: f64,
    },
    MoreClosed {
        id: u32,
    },
    Action {
        name: String,
    },
    Navigate {
        value: String,
        #[serde(default)]
        engine: Option<preferences::SearchEngine>,
        #[serde(default, rename = "newTab")]
        new_tab: bool,
    },
    Find {
        value: String,
    },
    Opacity {
        value: u8,
        commit: bool,
    },
    Zoom {
        value: String,
    },
    Switch {
        id: usize,
        #[serde(default)]
        focus: bool,
    },
    CloseTab {
        id: usize,
    },
    Reorder {
        id: usize,
        target: usize,
    },
    TabMenu {
        id: usize,
        point: [i32; 2],
    },
    HistoryMenu {
        forward: bool,
        point: [i32; 2],
    },
    BookmarkItem {
        id: String,
        operation: library::BookmarkOperation,
    },
    ProxyMenu {
        point: [i32; 2],
    },
    Dismiss,
    DismissOutside,
    ResizeGrip,
    AddressFocus {
        focused: bool,
    },
}

#[tauri::command]
pub(super) fn chrome(webview: tauri::Webview, request: Request) -> std::result::Result<(), String> {
    let trusted_view = webview.window().label() == "main"
        && webview
            .label()
            .split_once('-')
            .is_some_and(|(prefix, _)| prefix == LABEL);
    if !trusted_view {
        return Err("Invalid toolbar webview".into());
    }
    let hwnd = webview
        .window()
        .hwnd()
        .map_err(|error| error.to_string())?
        .0 as usize;
    let label = webview.label().to_owned();
    webview
        .run_on_main_thread(move || enqueue(HWND(hwnd as *mut _), label, request))
        .map_err(|error| error.to_string())
}

fn enqueue(hwnd: HWND, label: String, request: Request) {
    INBOX.with(|queue| {
        let mut queue = queue.borrow_mut();
        let pending = queue.is_empty();
        queue.push((label, request));
        if pending && unsafe { PostMessageW(Some(hwnd), REQUEST, WPARAM(0), LPARAM(0)) }.is_err() {
            queue.clear();
        }
    });
}

pub(super) unsafe fn dispatch(hwnd: HWND) {
    let requests = INBOX.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    for (label, request) in requests {
        let allowed = APP.with(|state| {
            state.borrow().as_ref().is_some_and(|app| {
                app.chrome
                    .view
                    .as_ref()
                    .is_some_and(|view| view.webview.label() == label)
                    && allowed_while_hidden_or_locked(
                        &request,
                        app.visible,
                        app.locked,
                        app.privacy_locked,
                    )
            })
        });
        if !allowed {
            continue;
        }
        match request {
            Request::TabMenu { id, point } => {
                browser::tab_menu(hwnd, id, menu_anchor(hwnd, point));
            }
            Request::HistoryMenu { forward, point } => {
                navigation_history::request(hwnd, forward, menu_anchor(hwnd, point));
            }
            Request::BookmarkItem { id, operation } => library::bookmark_item(hwnd, &id, operation),
            Request::ProxyMenu { point } => {
                let anchor = menu_anchor(hwnd, point);
                mutate(|app| app.dismiss_chrome());
                proxy_menu(hwnd, anchor);
            }
            _ => mutate(|app| app.chrome_request(request)),
        }
    }
}

fn allowed_while_hidden_or_locked(
    request: &Request,
    visible: bool,
    locked: bool,
    privacy_locked: bool,
) -> bool {
    matches!(request, &Request::Ready | &Request::PrivacyRendered { .. })
        || (visible && !locked)
        || (visible
            && privacy_locked
            && matches!(
                request,
                &Request::PrivacyUnlock { .. } | &Request::PrivacyHide | &Request::ResizeGrip
            ))
}

unsafe fn menu_anchor(hwnd: HWND, point: [i32; 2]) -> tray_menu::Anchor {
    let address_at_top = APP.with_borrow(|state| {
        state
            .as_ref()
            .is_some_and(|app| app.preferences.address_at_top)
    });
    tray_menu::Anchor {
        point: screen(hwnd, point),
        above: !address_at_top,
    }
}

unsafe fn screen(hwnd: HWND, [x, y]: [i32; 2]) -> POINT {
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let mut point = POINT {
        x: ui::physical(x, dpi),
        y: ui::physical(y, dpi),
    };
    let _ = ClientToScreen(hwnd, &mut point);
    point
}

impl App {
    unsafe fn chrome_request(&mut self, request: Request) {
        if self.privacy_wiping
            || (self.privacy_locked
                && !matches!(
                    request,
                    Request::Ready
                        | Request::PrivacyUnlock { .. }
                        | Request::PrivacyHide
                        | Request::PrivacyRendered { .. }
                        | Request::ResizeGrip
                ))
        {
            return;
        }
        match request {
            Request::PrivacyUnlock { pin } => self.unlock_privacy(&pin),
            Request::PrivacyHide if self.privacy_locked => self.hide(false),
            Request::PrivacyRendered { epoch }
                if self.privacy_locked && epoch == self.privacy_epoch =>
            {
                self.privacy_screen_ready = true;
                self.layout();
                if self.visible && GetForegroundWindow() == self.hwnd {
                    self.restore_focus();
                }
            }
            Request::MoreHeight { height } if (1.0..=4096.0).contains(&height) => {
                if self.more_height != height {
                    self.more_height = height;
                    self.layout();
                }
            }
            Request::MoreClosed { id }
                if self.more_closing.is_some_and(|(closing, _)| closing == id) =>
            {
                self.finish_more_close();
                self.layout();
            }
            Request::Ready => {
                if let Some(view) = &mut self.chrome.view {
                    view.ready = true;
                    view.state.replace(Value::Null);
                }
                self.layout();
                if self.visible && self.privacy_locked {
                    self.restore_focus();
                } else if self.visible && !self.locked {
                    if let Some(id) = self.chrome.requested_focus.get() {
                        self.chrome.focus(id);
                    }
                }
            }
            Request::Action { name } => {
                let action = match name.as_str() {
                    "more" => MORE,
                    "back" => BACK,
                    "forward" => FORWARD,
                    "refresh" => RELOAD,
                    "new" => NEW,
                    "address" => ADDRESS,
                    "bookmarks" => BOOKMARKS,
                    "add_bookmark" => ADD_BOOKMARK,
                    "bookmark_manager" => BOOKMARK_MANAGER,
                    "history" => HISTORY,
                    "pin" => PIN,
                    "zoom" => ZOOM,
                    "zoom_in" => ZOOM_UP,
                    "zoom_out" => ZOOM_DOWN,
                    "zoom_reset" => ZOOM_RESET,
                    "opacity" => OPACITY,
                    "browser" => OPEN_EXTERNAL,
                    "ua" => MOBILE,
                    "theme" => DARK_THEME,
                    "settings" => SETTINGS,
                    "clean" => CLEAN,
                    "lock" => LOCK,
                    "hide" => HIDE,
                    "find" => FIND,
                    "find_prev" => FIND_PREVIOUS,
                    "find_next" => FIND_NEXT,
                    "find_close" => FIND_CLOSE,
                    "address_position" => {
                        let top = !self.preferences.address_at_top;
                        if let Err(error) =
                            self.update_preferences(|prefs| prefs.address_at_top = top)
                        {
                            show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                        }
                        return;
                    }
                    _ => return,
                };
                let from_more = self.more_open && self.more_sheet();
                let keep_sheet = match action {
                    MORE | BOOKMARKS => true,
                    OPACITY => from_more || self.opacity_preview.is_some(),
                    ZOOM => from_more || self.zoom_open,
                    ZOOM_DOWN | ZOOM_UP | ZOOM_RESET => self.zoom_open,
                    _ => false,
                };
                if (self.more_open || self.bookmark_sheet.is_some()) && !keep_sheet {
                    self.dismiss_chrome();
                }
                self.action(action);
            }
            Request::Navigate {
                value,
                engine,
                new_tab,
            } => self.submit_address(&value, engine, new_tab),
            Request::Find { value } => self.set_find_term(value),
            Request::Opacity { value, commit } => self.preview_opacity(value.min(100), commit),
            Request::Zoom { value } if self.zoom_open => {
                if let Some(factor) = preferences::parse_zoom(&value) {
                    self.set_page_zoom(factor);
                    self.close_zoom();
                } else {
                    self.chrome.focus("zoom-input");
                }
            }
            Request::Switch { id, focus } if id >= TAB_BUTTON => {
                self.browser_action(id);
                if focus {
                    self.chrome.focus("active-tab");
                }
            }
            Request::CloseTab { id } => self.close_web_tab(id),
            Request::Reorder { id, target } => self.reorder_tab(id, target),
            Request::Dismiss => {
                if self.bookmark_sheet.is_some() {
                    self.close_bookmarks();
                } else if self.zoom_open {
                    self.close_zoom();
                } else if self.opacity_preview.is_some() {
                    self.close_opacity();
                } else {
                    self.dismiss_chrome();
                    self.restore_focus();
                }
            }
            Request::DismissOutside => self.dismiss_chrome(),
            Request::ResizeGrip => {
                let _ = ReleaseCapture();
                let _ = PostMessageW(
                    Some(self.hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(SC_SIZE as usize | WMSZ_BOTTOMRIGHT as usize),
                    LPARAM(0),
                );
            }
            Request::AddressFocus { focused } => self.chrome.address_focused.set(focused),
            _ => {}
        }
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    #[test]
    fn privacy_render_receipt_is_always_dispatched() {
        let request = Request::PrivacyRendered { epoch: 1 };
        assert!(allowed_while_hidden_or_locked(&request, false, true, true));
    }

    #[test]
    fn visible_locked_privacy_allows_only_privacy_controls() {
        for request in [
            Request::PrivacyUnlock { pin: "1234".into() },
            Request::PrivacyHide,
            Request::ResizeGrip,
        ] {
            assert!(allowed_while_hidden_or_locked(&request, true, true, true));
        }

        assert!(!allowed_while_hidden_or_locked(
            &Request::Action {
                name: "hide".into()
            },
            true,
            true,
            true,
        ));
    }

    #[test]
    fn privacy_controls_stay_blocked_when_hidden_or_privacy_is_off() {
        let unlock = Request::PrivacyUnlock { pin: "1234".into() };
        assert!(!allowed_while_hidden_or_locked(&unlock, false, true, true));
        assert!(!allowed_while_hidden_or_locked(&unlock, true, true, false));
    }
}
