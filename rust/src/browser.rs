use super::*;
use preferences::SearchEngine;
use std::cell::Cell;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoTaskMemPWSTR,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    CustomItemSelectedEventHandler, DocumentTitleChangedEventHandler, DownloadStartingEventHandler,
    ExecuteScriptCompletedHandler, FocusChangedEventHandler,
    LaunchingExternalUriSchemeEventHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, ScriptDialogOpeningEventHandler, SourceChangedEventHandler,
    WebResourceRequestedEventHandler, WindowCloseRequestedEventHandler,
    ZoomFactorChangedEventHandler,
};
use windows::core::{Interface, BOOL, PWSTR};

pub(super) struct Tab {
    id: usize,
    title: String,
    url: String,
    target: String,
    popup: Option<PopupRequest>,
    reopens: Option<usize>,
    pub controller: Option<ICoreWebView2Controller>,
    web_visible: Cell<Option<bool>>,
    muted_before_boss: Option<bool>,
    frames: Option<Rc<RefCell<Vec<ICoreWebView2Frame2>>>>,
    status: Rc<RefCell<browser_status::Status>>,
    scripts: Option<userscripts::Runtime>,
    pub zoom: f64,
    desktop_ua: HSTRING,
    zoom_site: Option<String>,
    started: bool,
    mode_in_flight: bool,
    reload_for_mode: bool,
}

pub(super) enum Popup {
    External(String),
    Tab(String, PopupRequest),
}

impl SearchEngine {
    fn query_prefix(&self) -> &'static str {
        match self {
            Self::Google => "https://www.google.com/search?q=",
            Self::Bing => "https://www.bing.com/search?q=",
            Self::Baidu => "https://www.baidu.com/s?wd=",
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
        }
    }
}

pub(super) struct PopupRequest {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl Drop for PopupRequest {
    fn drop(&mut self) {
        unsafe {
            let _ = self.deferral.Complete();
        }
    }
}

struct Startup {
    environment: ICoreWebView2Environment,
    targets: Vec<String>,
    active: usize,
}

thread_local! {
    static STARTUP: RefCell<Option<Startup>> = const { RefCell::new(None) };
}

pub(super) unsafe fn finish_begin(hwnd: HWND) {
    let Some(Startup {
        environment,
        targets,
        active,
    }) = STARTUP.with(RefCell::take)
    else {
        return;
    };
    let Some((window, profile)) = APP.with(|state| {
        let state = state.borrow();
        let app = state.as_ref()?;
        Some((app.chrome.window.clone(), app.profile.clone()))
    }) else {
        return;
    };
    // Creating the Wry controller pumps native messages. Keep APP available for those messages.
    match chrome::Chrome::create_view(window, &environment, profile) {
        Ok(view) => {
            mutate(|app| {
                app.chrome.install(view);
                app.chrome.change_theme(app.preferences.dark_theme);
                app.privacy_screen_ready = false;
                app.environment = Some(environment);
                let focus_address = app.address_focus;
                for target in targets {
                    app.new_tab(target, false);
                }
                if !app.tabs.is_empty() {
                    app.switch_tab(active.min(app.tabs.len() - 1), focus_address);
                }
            });
            tray_menu::prepare(hwnd);
        }
        Err(error) => {
            mutate(|app| app.startup_error(&error));
            show_error(hwnd, &error);
        }
    }
}

pub(super) unsafe fn begin(
    hwnd: HWND,
    profile: &std::path::Path,
    targets: Vec<String>,
    active: usize,
    proxy: Option<&str>,
) -> Result<()> {
    let wide: Vec<u16> = profile.as_os_str().encode_wide().chain(Some(0)).collect();
    let profile = PCWSTR(wide.as_ptr());
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, env| {
            let ready = result.and_then(|_| env.ok_or_else(|| Error::from(E_POINTER)));
            match ready {
                Ok(environment) => {
                    STARTUP.with(|slot| {
                        slot.replace(Some(Startup {
                            environment,
                            targets,
                            active,
                        }))
                    });
                    PostMessageW(Some(hwnd), chrome::INITIALIZE, WPARAM(0), LPARAM(0))?;
                }
                Err(error) => {
                    let error = if error.code().0 as u32 == 0x8007139F {
                        Error::new(error.code(), "WebView2 配置仍被其他 TrayChrome 实例占用。关闭共享此浏览器数据的实例后再重试。")
                    } else {
                        error
                    };
                    mutate(|app| app.startup_error(&error));
                    show_error(hwnd, &error);
                }
            }
            Ok(())
        },
    ));
    let mut arguments = Vec::new();
    if let Some(proxy) = proxy {
        arguments.push(format!(
            "--proxy-server={proxy} --proxy-bypass-list=localhost;127.0.0.1"
        ));
    }
    #[cfg(feature = "desktop-test")]
    if let Some(port) = std::env::var("TRAYCHROME_DESKTOP_TEST_PORT")
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
    {
        arguments.push(format!(
            "--remote-debugging-port={port} --remote-debugging-address=127.0.0.1"
        ));
    }
    if arguments.is_empty() {
        return CreateCoreWebView2EnvironmentWithOptions(None, profile, None, &handler);
    }
    let options: ICoreWebView2EnvironmentOptions =
        webview2_com::CoreWebView2EnvironmentOptions::default().into();
    options.SetAdditionalBrowserArguments(&HSTRING::from(arguments.join(" ")))?;
    CreateCoreWebView2EnvironmentWithOptions(None, profile, &options, &handler)
}

pub(super) unsafe fn bind_shortcuts(
    controller: &ICoreWebView2Controller,
    hwnd: HWND,
) -> Result<()> {
    controller.add_AcceleratorKeyPressed(
        &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut key = 0;
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
                if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                {
                    if let Some(action) = shortcut(key) {
                        args.SetHandled(true)?;
                        let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                        args.PhysicalKeyStatus(&mut status)?;
                        if !status.WasKeyDown.as_bool() {
                            PostMessageW(Some(hwnd), ACTION, WPARAM(action), LPARAM(0))?;
                        }
                    }
                }
            }
            Ok(())
        })),
        &mut 0,
    )?;
    Ok(())
}

impl App {
    pub(super) unsafe fn browser_action(&mut self, action: usize) {
        match action {
            NEW => self.new_tab(self.preferences.home.clone(), true),
            CLOSE => self.close_tab(self.active),
            REOPEN => {
                if !self.tabs.iter().any(|tab| tab.reopens.is_some()) {
                    if let Some((id, url)) = self.closed_tabs.last().cloned() {
                        self.create_tab(url, false, true, None, Some(id));
                    }
                }
            }
            NEXT | PREVIOUS if !self.tabs.is_empty() => {
                let count = self.tabs.len();
                let jump = if action == NEXT { 1 } else { count - 1 };
                self.switch_tab((self.active + jump) % count, false);
            }
            ADDRESS => {
                self.reveal_chrome();
                self.address_focus = true;
                self.restore_focus();
            }
            BACK | FORWARD | RELOAD => {
                if let Some(tab) = self.tabs.get(self.active) {
                    let hwnd = self.hwnd;
                    tab.with_view(move |view| {
                        let result = match action {
                            BACK => view.GoBack(),
                            FORWARD => view.GoForward(),
                            _ => view.Reload(),
                        };
                        if let Err(error) = result {
                            show_error(hwnd, &error);
                        }
                    });
                }
                self.address_focus = false;
                self.restore_focus();
            }
            TAB_BUTTON.. => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.id == action) {
                    self.switch_tab(index, false);
                }
            }
            _ => {}
        }
    }

    pub(super) unsafe fn new_tab(&mut self, target: String, focus_address: bool) {
        self.create_tab(target, focus_address, true, None, None);
    }

    pub(super) unsafe fn open_popup(&mut self, target: String, request: PopupRequest) {
        self.create_tab(target, false, true, Some(request), None);
    }

    pub(super) unsafe fn open_script_tab(&mut self, target: String, active: bool) {
        self.create_tab(target, false, active || self.tabs.is_empty(), None, None);
    }

    unsafe fn create_tab(
        &mut self,
        target: String,
        focus_address: bool,
        active: bool,
        popup: Option<PopupRequest>,
        reopens: Option<usize>,
    ) {
        let Some(environment) = self.environment.clone() else {
            return;
        };
        if focus_address {
            self.reveal_chrome();
        }
        let id = self.next_tab;
        self.next_tab += 1;
        let hwnd = self.hwnd;
        let previous = self.active_tab_id();
        self.tabs.push(Tab {
            id,
            title: String::new(),
            url: target.clone(),
            status: Rc::new(RefCell::new(browser_status::Status::new(target.clone()))),
            target,
            popup,
            reopens,
            controller: None,
            web_visible: Cell::new(None),
            frames: None,
            muted_before_boss: None,
            scripts: None,
            zoom: self.preferences.default_zoom,
            desktop_ua: HSTRING::new(),
            zoom_site: None,
            started: false,
            mode_in_flight: false,
            reload_for_mode: false,
        });
        if active {
            self.switch_tab(self.tabs.len() - 1, focus_address);
        } else {
            self.layout();
            instances::schedule(hwnd);
        }
        self.create_tab_controller(environment, id, previous, true);
    }

    unsafe fn create_tab_controller(
        &mut self,
        environment: ICoreWebView2Environment,
        id: usize,
        previous: Option<usize>,
        retry: bool,
    ) {
        let callback_environment = environment.clone();
        #[cfg(feature = "desktop-test")]
        let failure = std::fs::read_to_string(self.data_root.join("fail-tab-initialization"))
            .ok()
            .and_then(|request| {
                let (mode, url) = request.split_once('\n')?;
                let tab = self.tabs.iter().find(|tab| tab.id == id)?;
                if tab.target != url.trim() {
                    return None;
                }
                if retry {
                    Some(Error::from(windows::core::HRESULT(0x80010108u32 as i32)))
                } else if mode.trim() == "fail" {
                    Some(Error::new(
                        E_FAIL,
                        "Desktop test: tab initialization failed",
                    ))
                } else {
                    None
                }
            });
        let handler =
            CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, value| {
                let ready = result.and_then(|_| value.ok_or_else(|| Error::from(E_POINTER)));
                #[cfg(feature = "desktop-test")]
                let ready = if let Some(error) = failure {
                    if let Ok(controller) = ready {
                        let _ = controller.Close();
                    }
                    Err(error)
                } else {
                    ready
                };
                mutate(|app| {
                    let result = match ready {
                        Ok(controller) => {
                            let result = app.initialize_tab(id, controller.clone());
                            if result.is_err() {
                                let _ = controller.Close();
                            }
                            result
                        }
                        Err(error) => Err(error),
                    };
                    if let Err(error) = result {
                        app.tab_initialization_failed(
                            callback_environment,
                            id,
                            previous,
                            retry,
                            error,
                        );
                    }
                });
                Ok(())
            }));
        if let Err(error) = environment.CreateCoreWebView2Controller(self.page_host.hwnd, &handler)
        {
            self.tab_initialization_failed(environment, id, previous, retry, error);
        }
    }

    unsafe fn tab_initialization_failed(
        &mut self,
        environment: ICoreWebView2Environment,
        id: usize,
        previous: Option<usize>,
        retry: bool,
        error: Error,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if retry && error.code() == windows::core::HRESULT(0x80010108u32 as i32) {
            let tab = &mut self.tabs[index];
            tab.controller = None;
            tab.scripts = None;
            tab.frames = None;
            tab.muted_before_boss = None;
            tab.started = false;
            tab.mode_in_flight = false;
            self.create_tab_controller(environment, id, previous, false);
            return;
        }
        self.startup_error(&error);
        dismiss_tab_menus();
        self.tabs.remove(index).close();
        if !self.tabs.is_empty() {
            let selected = if self.active == index {
                previous
                    .and_then(|previous| self.tabs.iter().position(|tab| tab.id == previous))
                    .unwrap_or_else(|| index.min(self.tabs.len() - 1))
            } else {
                self.active - usize::from(index < self.active)
            };
            self.switch_tab(selected, false);
        } else {
            self.active = 0;
            self.layout();
        }
        show_error(self.hwnd, &error);
    }

    unsafe fn initialize_tab(
        &mut self,
        id: usize,
        controller: ICoreWebView2Controller,
    ) -> Result<()> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return controller.Close();
        };
        let hwnd = self.hwnd;
        let view = controller.CoreWebView2()?;
        let settings = view.Settings()?;
        if self.privacy_locked {
            controller.SetIsVisible(false)?;
            configure_privacy_webview(&view, true);
        }
        attach_privacy_guards(&view)?;
        let mut desktop_ua = PWSTR::null();
        settings
            .cast::<ICoreWebView2Settings2>()?
            .UserAgent(&mut desktop_ua)?;
        let desktop_ua = HSTRING::from(CoTaskMemPWSTR::from(desktop_ua).to_string());
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        page_display::apply_theme(&controller, self.preferences.dark_theme)?;
        if self.tabs[index].popup.is_none() {
            adblock::attach(&view, self.ad_filter.clone())?;
            attach_start_page(&view)?;
        } else {
            view.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    PostMessageW(Some(hwnd), TAB_WEB_CLOSE, WPARAM(id), LPARAM(0))
                })),
                &mut 0,
            )?;
        }
        basic_auth::attach(&view, self.data_root.clone(), self.hwnd)?;
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        bind_shortcuts(&controller, hwnd)?;
        controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                PostMessageW(Some(hwnd), chrome::PAGE_FOCUSED, WPARAM(id), LPARAM(0))
            })),
            &mut 0,
        )?;
        view.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |_, _| {
                PostMessageW(Some(hwnd), TAB_PAGE_ZOOM, WPARAM(id), LPARAM(0))?;
                PostMessageW(Some(hwnd), TAB_DETAILS, WPARAM(id), LPARAM(0))
            })),
            &mut 0,
        )?;
        controller.add_ZoomFactorChanged(
            &ZoomFactorChangedEventHandler::create(Box::new(move |_, _| {
                PostMessageW(Some(hwnd), TAB_NATIVE_ZOOM, WPARAM(id), LPARAM(0))
            })),
            &mut 0,
        )?;
        view.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |_, _| {
                PostMessageW(Some(hwnd), TAB_DETAILS, WPARAM(id), LPARAM(0))
            })),
            &mut 0,
        )?;
        view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut url = PWSTR::null();
                    args.Uri(&mut url)?;
                    let url = CoTaskMemPWSTR::from(url).to_string();
                    args.SetHandled(true)?;
                    if privacy::locked() {
                        return Ok(());
                    }
                    let mut user_initiated = BOOL::default();
                    let _ = args.IsUserInitiated(&mut user_initiated);
                    let popup = if user_initiated.as_bool()
                        && window_mouse::take_external_click(id)
                        && data::is_http_url(&url)
                    {
                        Popup::External(url)
                    } else {
                        let deferral = args.GetDeferral()?;
                        Popup::Tab(url, PopupRequest { args, deferral })
                    };
                    POPUPS.with(|queue| {
                        queue.borrow_mut().push(popup);
                        if let Err(error) =
                            PostMessageW(Some(hwnd), TAB_POPUP, WPARAM(0), LPARAM(0))
                        {
                            let abandoned = queue.borrow_mut().pop();
                            drop(abandoned);
                            return Err(error);
                        }
                        Ok(())
                    })?;
                }
                Ok(())
            })),
            &mut 0,
        )?;
        let root = self.data_root.clone();
        let frames = browser_status::track_frames(&view);
        let navigation_frames = frames.clone();
        view.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |view, args| {
                if let Some(view) = view.as_ref().filter(|_| privacy::locked()) {
                    pause_media(view, Some(&navigation_frames));
                }
                PostMessageW(Some(hwnd), TAB_PAGE_ZOOM, WPARAM(id), LPARAM(1))?;
                if let (Some(view), Some(args)) = (view, args) {
                    let mut success = BOOL::default();
                    args.IsSuccess(&mut success)?;
                    let mut status = 0;
                    if let Ok(args) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
                        let _ = args.HttpStatusCode(&mut status);
                    }
                    if success.as_bool() && status < 400 {
                        let (url, title) = page_details(&view);
                        history::record(hwnd, &root, url, title);
                    }
                }
                Ok(())
            })),
            &mut 0,
        )?;
        let auth_root = self.data_root.clone();
        let scripts = userscripts::attach(
            &view,
            self.data_root.clone(),
            hwnd,
            Box::new(move |url| {
                SCRIPT_INSTALLS.with(|queue| queue.borrow_mut().push(url));
                let _ = PostMessageW(Some(hwnd), SCRIPT_INSTALL, WPARAM(0), LPARAM(0));
            }),
            Box::new(move || {
                let _ = PostMessageW(Some(hwnd), OPEN_PANEL, WPARAM(SCRIPT_SETTINGS), LPARAM(0));
            }),
            Box::new(move |view, environment, menu, root_menu| {
                browser_menu(view, environment, menu, root_menu, &auth_root, hwnd)
            }),
        )?;
        browser_status::attach(&view, &self.tabs[index].status, hwnd, id)?;
        self.tabs[index].frames = Some(frames);
        self.tabs[index].scripts = Some(scripts);
        self.tabs[index].desktop_ua = desktop_ua;
        self.tabs[index].controller = Some(controller);
        self.tabs[index].web_visible.set(None);
        if self.boss_hidden || self.privacy_locked {
            self.mute_tabs(true);
        }
        self.layout();
        self.refresh_zoom(id, false);
        self.apply_mode(index)?;
        if let Some(closed) = self.tabs[index].reopens.take() {
            self.closed_tabs.retain(|(id, _)| *id != closed);
        }
        if self.visible && index == self.active && !self.locked {
            self.restore_focus();
        }
        Ok(())
    }

    unsafe fn apply_mode(&mut self, index: usize) -> Result<()> {
        let tab = &mut self.tabs[index];
        if tab.mode_in_flight {
            return Ok(());
        }
        let Some(view) = tab.controller.as_ref().and_then(core) else {
            return Ok(());
        };
        let hwnd = self.hwnd;
        let id = tab.id;
        let generation = self.mode_generation;
        page_display::mode(
            &view,
            self.preferences.mobile,
            &tab.desktop_ua,
            hwnd,
            move || {
                let _ = PostMessageW(Some(hwnd), TAB_MODE_READY, WPARAM(id), LPARAM(generation));
            },
        )?;
        tab.mode_in_flight = true;
        Ok(())
    }

    pub(super) unsafe fn finish_mode(&mut self, id: usize, generation: isize) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.tabs[index].mode_in_flight = false;
        if self.mode_generation != generation {
            if let Err(error) = self.apply_mode(index) {
                show_error(self.hwnd, &error);
            }
            return;
        }
        let tab = &mut self.tabs[index];
        if tab.popup.is_some() {
            // Scripts must be registered before WebView2 connects the opener to this tab.
            let hwnd = self.hwnd;
            tab.with_view(move |_| {
                let _ = PostMessageW(Some(hwnd), TAB_POPUP_READY, WPARAM(id), LPARAM(0));
            });
        } else if !tab.started {
            tab.started = true;
            tab.navigate(tab.target.clone(), self.hwnd);
            self.startup_ready();
        } else if std::mem::take(&mut tab.reload_for_mode) {
            tab.with_view(|view| {
                let _ = view.Reload();
            });
        }
        self.refresh_zoom(id, true);
    }

    pub(super) unsafe fn finish_popup(&mut self, id: usize) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        let Some(popup) = tab.popup.take() else {
            return;
        };
        let Some(view) = tab.controller.as_ref().and_then(core) else {
            return;
        };
        let result = popup
            .args
            .SetNewWindow(&view)
            .and_then(|()| adblock::attach(&view, self.ad_filter.clone()));
        tab.started = result.is_ok();
        drop(popup);
        if let Err(error) = result {
            self.close_web_tab(id);
            show_error(self.hwnd, &error);
        }
    }

    pub(super) unsafe fn change_preferences(&mut self, updated: preferences::Preferences) {
        let mode_changed = updated.mobile != self.preferences.mobile;
        let default_zoom_changed = updated.default_zoom != self.preferences.default_zoom;
        let zoom_changed =
            default_zoom_changed || updated.site_zooms != self.preferences.site_zooms;
        let theme_changed = updated.dark_theme != self.preferences.dark_theme;
        let corners_changed = updated.rounded != self.preferences.rounded
            || updated.radius != self.preferences.radius;
        let page_corners_changed = updated.page_rounded != self.preferences.page_rounded;
        let toolbar_changed = updated.bottom_toolbar != self.preferences.bottom_toolbar
            || updated.address_at_top != self.preferences.address_at_top;
        let animation_changed = updated.animation != self.preferences.animation;
        let search_engine_changed = updated.search_engine != self.preferences.search_engine;
        let ad_changed = updated.adblock != self.preferences.adblock;
        let ad_enabled_changed = updated.adblock.enabled != self.preferences.adblock.enabled;
        self.preferences = updated;
        if animation_changed && !self.preferences.animation {
            self.finish_more_close();
        }
        if corners_changed {
            corners::set_radius(self.preferences.corner_radius());
            window_mouse::passthrough::refresh_radius();
            manager::refresh_corners(&self.preferences);
            tray_menu::refresh_corners();
        }
        if toolbar_changed {
            self.dismiss_chrome();
        }
        if theme_changed {
            let dark = self.preferences.dark_theme;
            self.chrome.change_theme(dark);
            tray_menu::change_theme(dark);
            manager::change_theme(dark);
            for controller in self.tabs.iter().filter_map(|tab| tab.controller.as_ref()) {
                let _ = page_display::apply_theme(controller, dark);
            }
        }
        if corners_changed
            || page_corners_changed
            || toolbar_changed
            || theme_changed
            || animation_changed
            || search_engine_changed
        {
            self.layout();
        }
        if ad_changed {
            *self.ad_filter.borrow_mut() = adblock::Filter::new(&self.preferences.adblock);
            if ad_enabled_changed {
                for view in self
                    .tabs
                    .iter()
                    .filter(|tab| tab.popup.is_none())
                    .filter_map(|tab| tab.controller.as_ref().and_then(core))
                {
                    if let Err(error) =
                        adblock::set_enabled(&view, self.preferences.adblock.enabled)
                    {
                        show_error(self.hwnd, &error);
                    }
                }
                manager::ad_toggled(self.preferences.adblock.enabled);
            }
        }
        if mode_changed {
            self.mode_generation += 1;
            for index in 0..self.tabs.len() {
                let tab = &mut self.tabs[index];
                tab.reload_for_mode = index == self.active && tab.session_url() != "about:blank";
                if let Err(error) = self.apply_mode(index) {
                    show_error(self.hwnd, &error);
                }
            }
        }
        if zoom_changed {
            let ids: Vec<_> = self.tabs.iter().map(|tab| tab.id).collect();
            for tab in &mut self.tabs {
                if default_zoom_changed && tab.zoom_site.is_none() {
                    tab.zoom = self.preferences.default_zoom;
                }
            }
            for id in ids {
                self.refresh_zoom(id, true);
            }
        }
    }

    pub(super) unsafe fn refresh_zoom(&mut self, id: usize, reread: bool) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = &mut self.tabs[index];
        let site = preferences::site(&tab.session_url());
        if let Some(site) = &site {
            if reread || tab.zoom_site.as_ref() != Some(site) {
                tab.zoom = self.preferences.zoom_for(&self.data_root, site);
            }
        } else if tab.zoom_site.is_some() {
            tab.zoom = self.preferences.default_zoom;
        }
        tab.zoom_site = site;
        tab.apply_zoom(self.preferences.mobile);
        if index == self.active {
            self.layout();
        }
    }

    pub(super) unsafe fn native_zoom_changed(&mut self, id: usize) {
        let Some(tab) = self.tabs.get(self.active).filter(|tab| tab.id == id) else {
            return;
        };
        let Some(controller) = &tab.controller else {
            return;
        };
        let mut factor = 1.0;
        let expected = if self.preferences.mobile {
            1.0
        } else {
            tab.zoom
        };
        if controller.ZoomFactor(&mut factor).is_ok() && (factor - expected).abs() >= 0.001 {
            self.set_page_zoom((tab.zoom * factor / expected).clamp(0.3, 3.0));
        }
    }

    pub(super) fn page_zoom(&self) -> f64 {
        self.tabs
            .get(self.active)
            .map_or(self.preferences.default_zoom, |tab| tab.zoom)
    }

    pub(super) fn current_zoom_site(&self) -> Option<String> {
        preferences::site(&self.tabs.get(self.active)?.session_url())
    }

    pub(super) unsafe fn set_page_zoom(&mut self, factor: f64) {
        if let Some(site) = self.current_zoom_site() {
            match preferences::Preferences::update(&self.data_root, |prefs| {
                prefs.site_zooms.insert(site, factor);
                Ok(())
            }) {
                Ok(updated) => {
                    let mut prefs = self.preferences.clone();
                    prefs.site_zooms = updated.site_zooms;
                    self.change_preferences(prefs);
                }
                Err(error) => {
                    show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                    return;
                }
            }
        } else if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.zoom = factor;
            tab.apply_zoom(self.preferences.mobile);
        }
        self.layout();
    }

    pub(super) unsafe fn submit_address(
        &mut self,
        value: &str,
        engine: Option<SearchEngine>,
        new_tab: bool,
    ) {
        self.dismiss_chrome();
        let target = address_target(
            value.trim(),
            engine.unwrap_or(self.preferences.search_engine),
        );
        if new_tab {
            self.new_tab(target, false);
        } else {
            self.navigate_active(target);
        }
    }

    unsafe fn navigate_active(&mut self, target: String) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.target = target.clone();
            tab.navigate(target, self.hwnd);
            self.address_focus = false;
            self.restore_focus();
        } else {
            self.new_tab(target, false);
        }
        instances::schedule(self.hwnd);
    }

    pub(super) unsafe fn open_library_url(&mut self, url: String) {
        self.address_focus = false;
        self.show();
        self.navigate_active(url);
    }

    pub(super) unsafe fn apply_tab_urls(&mut self, targets: Vec<String>) {
        if targets.len() < self.tabs.len() {
            dismiss_tab_menus();
        }
        let order: Vec<_> = (self.active < self.tabs.len())
            .then_some(self.active)
            .into_iter()
            .chain((0..self.tabs.len()).filter(|&index| index != self.active))
            .collect();
        for (&index, target) in order.iter().zip(&targets) {
            let tab = &mut self.tabs[index];
            if tab.group_url() != *target {
                tab.target.clone_from(target);
                tab.navigate(target.clone(), self.hwnd);
            }
        }
        for &index in order.iter().skip(targets.len()).rev() {
            self.tabs.remove(index).close();
            self.active -= usize::from(index < self.active);
        }
        for target in targets.into_iter().skip(order.len()) {
            self.create_tab(target, false, self.tabs.is_empty(), None, None);
        }
    }

    pub(super) unsafe fn refresh_user_scripts(&self) {
        for tab in &self.tabs {
            tab.with_view(|_| {});
        }
    }

    unsafe fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            self.hide(false);
            return;
        }
        dismiss_tab_menus();
        let tab = self.tabs.remove(index);
        let url = tab.session_url();
        if tab.reopens.is_none()
            && !matches!(
                url.as_str(),
                "about:blank" | preferences::START_PAGE | preferences::BLANK_PAGE
            )
        {
            const MAX_CLOSED_TABS: usize = 20;
            if self.closed_tabs.len() == MAX_CLOSED_TABS {
                self.closed_tabs.remove(0);
            }
            self.closed_tabs.push((tab.id, url));
        }
        tab.close();
        let active = if index < self.active {
            self.active - 1
        } else {
            self.active
        };
        self.switch_tab(active.min(self.tabs.len() - 1), false);
    }

    pub(super) unsafe fn close_web_tab(&mut self, id: usize) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            if self.tabs.len() == 1 {
                self.new_tab(self.preferences.home.clone(), false);
                self.hide(false);
            }
            self.close_tab(index);
        }
    }

    unsafe fn switch_tab(&mut self, index: usize, focus_address: bool) {
        if self.active != index {
            dismiss_tab_menus();
            self.clear_link_status();
            self.dismiss_chrome();
        }
        self.active = index;
        if self.find.open {
            self.start_find();
        }
        instances::schedule(self.hwnd);
        self.address_focus = focus_address;
        self.refresh_tab(self.tabs[index].id);
        self.refresh_zoom(self.tabs[index].id, true);
        self.layout();
        if self.visible && !self.locked {
            self.restore_focus();
        }
    }

    pub(super) unsafe fn refresh_tab(&mut self, id: usize) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        let (url, title) = tab.page_details();
        let was_start = tab.is_start_page();
        tab.url = if url.is_empty() {
            tab.target.clone()
        } else {
            url
        };
        tab.title = title;
        let left_start = was_start && !tab.is_start_page() && self.active_tab_id() == Some(id);
        self.layout();
        if left_start && self.visible && !self.locked && self.chrome.has_focus() {
            self.restore_focus();
        }
    }

    pub(super) unsafe fn active_core(&self) -> Option<ICoreWebView2> {
        core(self.tabs.get(self.active)?.controller.as_ref()?)
    }

    pub(super) unsafe fn restore_focus(&self) {
        if self.privacy_locked {
            self.chrome.focus("privacy-pin-input");
        } else if self.address_focus && !self.clean {
            self.chrome.focus("address");
        } else if self.tabs.get(self.active).is_some_and(Tab::is_start_page) {
            self.chrome.focus("start-page");
        } else {
            self.chrome.cancel_focus();
            if let Some(controller) = self
                .tabs
                .get(self.active)
                .and_then(|tab| tab.controller.as_ref())
            {
                let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }

    pub(super) unsafe fn on_move(&self) {
        self.chrome.on_move();
        for controller in self.tabs.iter().filter_map(|tab| tab.controller.as_ref()) {
            let _ = controller.NotifyParentWindowPositionChanged();
        }
    }

    pub(super) unsafe fn reorder_tab(&mut self, id: usize, target: usize) {
        let Some(source) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let Some(destination) = self.tabs.iter().position(|tab| tab.id == target) else {
            return;
        };
        let active = self.active_tab_id();
        let tab = self.tabs.remove(source);
        self.tabs.insert(destination, tab);
        self.active = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == active)
            .unwrap_or(destination);
        self.layout();
        instances::schedule(self.hwnd);
    }

    pub(super) fn active_tab_id(&self) -> Option<usize> {
        self.tabs.get(self.active).map(|tab| tab.id)
    }

    unsafe fn reveal_chrome(&mut self) {
        if self.clean {
            self.clean = false;
            self.sync_mouse_hook();
            self.layout();
        }
    }

    pub(super) fn clear_link_status(&self) {
        if let Some(tab) = self.tabs.get(self.active) {
            tab.status.borrow_mut().clear_link();
        }
    }

    pub(super) unsafe fn layout(&self) {
        let mut client = RECT::default();
        let _ = GetClientRect(self.hwnd, &mut client);
        let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
        if self.privacy_locked {
            let mut bands = ui::Bands::new(self, client, dpi, "");
            bands.sheet = None;
            for tab in &self.tabs {
                if let Some(controller) = &tab.controller {
                    if tab.web_visible.get() != Some(false)
                        && controller.SetIsVisible(false).is_ok()
                    {
                        tab.web_visible.set(Some(false));
                    }
                }
            }
            self.page_host
                .layout(client, None, 0, self.preferences.dark_theme);
            self.chrome.set_visible(
                self.privacy_screen_ready && (self.visible || self.visibility_fade.is_some()),
            );
            self.chrome.render(
                client,
                &bands,
                None,
                json!({
                    "privacyLocked": true,
                    "privacyEpoch": self.privacy_epoch,
                    "privacyRemaining": self.privacy_remaining.filter(|count| *count <= 2),
                    "privacyFeedback": self.privacy_feedback,
                    "dark": self.preferences.dark_theme,
                    "animation": self.preferences.animation,
                    "layout": {
                        "padding": f64::from(bands.content.left) * 96.0 / f64::from(dpi),
                        "radius": self.preferences.corner_radius(),
                    },
                }),
            );
            return;
        }
        let tab = self.tabs.get(self.active);
        let start = tab.is_some_and(Tab::is_start_page);
        let loading = tab
            .filter(|_| !start)
            .and_then(|tab| tab.status.borrow().loading_text());
        if let Some(delay) = loading
            .as_ref()
            .and_then(|(_, delay)| *delay)
            .filter(|_| self.visible)
        {
            SetTimer(Some(self.hwnd), browser_status::SLOW_TIMER, delay, None);
        } else {
            let _ = KillTimer(Some(self.hwnd), browser_status::SLOW_TIMER);
        }
        let status = tab
            .filter(|_| self.visible && !self.locked)
            .map(|tab| {
                tab.status
                    .borrow()
                    .link()
                    .chars()
                    .take(400)
                    .collect::<String>()
            })
            .unwrap_or_default();
        let caption = if !status.is_empty() {
            status
        } else {
            loading
                .as_ref()
                .map(|(text, _)| text.clone())
                .unwrap_or_default()
        };
        let mut bands = ui::Bands::new(self, client, dpi, &caption);
        let sheet_kind = if self.bookmark_sheet.is_some() {
            "bookmarks"
        } else if self.more_sheet() {
            "more"
        } else if self.zoom_open {
            "zoom"
        } else {
            "opacity"
        };
        let sheet_visible = sheet_kind != "more" || self.more_height > 0.0;
        let animation = self.animations_enabled();
        if !animation && self.more_closing.is_some() && !self.sheet_open() {
            bands.sheet = None;
        }
        // Use the same rectangle for the WebView clip and the rendered sheet on each frame.
        // The hidden measuring pass stays out of the native input region.
        let sheet = if sheet_visible {
            self.chrome.sheet_frame(
                self.hwnd,
                sheet_kind,
                bands.sheet.filter(|_| self.visible && !self.locked),
                animation && self.more_closing.is_none(),
            )
        } else {
            let _ = KillTimer(Some(self.hwnd), chrome::SHEET_FRAME_TIMER);
            None
        };
        let closing = if animation { self.more_closing } else { None };
        let sheet_area = sheet.or(bands.sheet);
        bands.sheet = sheet;
        let showing = self.visible || self.visibility_fade.is_some();
        let page_clip = (showing
            && !start
            && tab.is_some_and(|tab| tab.controller.is_some())
            && bands.page.bottom > bands.page.top)
            .then(|| bands.page_clip());
        for (index, tab) in self.tabs.iter().enumerate() {
            if let Some(controller) = &tab.controller {
                let _ = controller.SetBounds(bands.page);
                let web_visible = page_clip.is_some() && index == self.active;
                if tab.web_visible.get() != Some(web_visible)
                    && controller.SetIsVisible(web_visible).is_ok()
                {
                    tab.web_visible.set(Some(web_visible));
                    if let Some(view) =
                        core(controller).and_then(|view| view.cast::<ICoreWebView2_19>().ok())
                    {
                        let level = if web_visible {
                            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                        } else {
                            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                        };
                        let _ = view.SetMemoryUsageTargetLevel(level);
                    }
                }
            }
        }
        let page_radius = if self.preferences.page_rounded {
            ui::PAGE_RADIUS
        } else {
            0
        };
        self.page_host.layout(
            client,
            page_clip,
            ui::physical(page_radius, dpi),
            self.preferences.dark_theme,
        );
        let mut back = BOOL::default();
        let mut forward = BOOL::default();
        if let Some(tab) = tab {
            if let Some(view) = tab.controller.as_ref().and_then(core) {
                if self.visible {
                    browser_status::request_presentation(&tab.status, &view, self.hwnd, tab.id);
                }
                let _ = view.CanGoBack(&mut back);
                let _ = view.CanGoForward(&mut forward);
            }
        }
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .map(|tab| {
                json!({
                    "id": tab.id,
                    "title": tab.title,
                    "url": displayed_url(&tab.url),
                })
            })
            .collect();
        let dip = |value: i32| f64::from(value) * 96.0 / f64::from(dpi);
        let rectangle = |rect: RECT| {
            [
                dip(rect.left - bands.content.left),
                dip(rect.top - bands.content.top),
                dip(rect.right - rect.left),
                dip(rect.bottom - rect.top),
            ]
        };
        self.chrome.set_visible(showing);
        self.chrome.render(client, &bands, page_clip, json!({
            "privacyLocked": false,
            "tabs": tabs, "active": self.active_tab_id(), "url": tab.map_or("", |tab| displayed_url(&tab.url)),
            "back": back.as_bool(), "forward": forward.as_bool(), "loading": loading.is_some(),
            "top": self.preferences.address_at_top, "dark": self.preferences.dark_theme, "clean": self.clean,
            "pinned": self.pinned, "mobile": self.preferences.mobile, "proxyPending": self.proxy_pending(),
            "find": self.find.open, "findTerm": self.find.term, "findCount": self.find.count,
            "opacity": self.displayed_opacity(), "zoom": preferences::zoom_text(self.page_zoom()),
            "quick": self.preferences.bottom_toolbar,
            "bookmarks": self.bookmark_sheet, "moreOpen": self.more_open,
            "sheetKind": sheet_kind,
            "moreMeasured": self.more_height > 0.0,
            "moreClosing": closing.map(|(id, _)| id),
            "animation": animation,
            "sheetRegion": page_clip.and(sheet).map(rectangle),
            "sheet": sheet_area.map(rectangle), "statusArea": bands.status.map(rectangle), "status": caption,
            "startArea": start.then(|| rectangle(bands.page)), "pageRadius": page_radius,
            "searchEngine": self.preferences.search_engine,
            "layout": {
                "edge": dip(bands.page.left - bands.content.left), "nav": ui::NAV, "tabs": ui::TABS, "find": ui::FIND_ROW,
                "padding": dip(bands.content.left), "radius": self.preferences.corner_radius(),
            }
        }));
    }

    pub(super) unsafe fn mute_tabs(&mut self, hide: bool) {
        for tab in &mut self.tabs {
            let Some(view) = tab.controller.as_ref().and_then(core) else {
                continue;
            };
            let Ok(audio) = view.cast::<ICoreWebView2_8>() else {
                continue;
            };
            if hide && (tab.muted_before_boss.is_none() || self.privacy_locked) {
                if tab.muted_before_boss.is_none() {
                    let mut muted = BOOL::default();
                    if audio.IsMuted(&mut muted).is_ok() && audio.SetIsMuted(true).is_ok() {
                        tab.muted_before_boss = Some(muted.as_bool());
                    }
                }
                pause_media(&view, tab.frames.as_deref());
            } else if !hide {
                if let Some(previous) = tab.muted_before_boss.take() {
                    let _ = audio.SetIsMuted(previous);
                }
            }
        }
    }
}

unsafe fn pause_media(view: &ICoreWebView2, frames: Option<&RefCell<Vec<ICoreWebView2Frame2>>>) {
    const PAUSE: PCWSTR = w!("(() => { function pause(root) { for (const media of root.querySelectorAll('video, audio')) { if (!media.paused) HTMLMediaElement.prototype.pause.call(media); } for (const element of root.querySelectorAll('*')) { if (element.shadowRoot) pause(element.shadowRoot); } } pause(document); })()");
    let done = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
    let _ = view.ExecuteScript(PAUSE, &done);
    if let Some(frames) = frames {
        for frame in frames.borrow().clone() {
            let _ = frame.ExecuteScript(PAUSE, &done);
        }
    }
}

unsafe fn configure_privacy_webview(view: &ICoreWebView2, locked: bool) {
    if let Ok(settings) = view.Settings() {
        let _ = settings.SetAreDevToolsEnabled(!locked);
        let _ = settings.SetAreDefaultContextMenusEnabled(!locked);
        let _ = settings.SetAreDefaultScriptDialogsEnabled(!locked);
    }
    if locked {
        if let Ok(downloads) = view.cast::<ICoreWebView2_9>() {
            let _ = downloads.CloseDefaultDownloadDialog();
        }
    }
}

unsafe fn attach_privacy_guards(view: &ICoreWebView2) -> Result<()> {
    view.add_PermissionRequested(
        &PermissionRequestedEventHandler::create(Box::new(|_, args| {
            if let Some(args) = args.filter(|_| privacy::locked()) {
                if let Ok(args) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                    args.SetSavesInProfile(false)?;
                }
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
            }
            Ok(())
        })),
        &mut 0,
    )?;
    view.add_ScriptDialogOpening(
        &ScriptDialogOpeningEventHandler::create(Box::new(|_, _| Ok(()))),
        &mut 0,
    )?;
    if let Ok(view) = view.cast::<ICoreWebView2_4>() {
        view.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args.filter(|_| privacy::locked()) {
                    args.SetCancel(true)?;
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut 0,
        )?;
    }
    if let Ok(view) = view.cast::<ICoreWebView2_18>() {
        view.add_LaunchingExternalUriScheme(
            &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args.filter(|_| privacy::locked()) {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut 0,
        )?;
    }
    Ok(())
}

impl App {
    pub(super) unsafe fn reapply_page_color_scheme(&self) {
        // Tauri WebViews can overwrite WebView2's profile-wide color scheme.
        for controller in self.tabs.iter().filter_map(|tab| tab.controller.as_ref()) {
            if let Err(error) =
                page_display::set_color_scheme(controller, self.preferences.dark_theme)
            {
                diagnostics::write(format_args!(
                    "Unable to restore webpage color scheme: {error}"
                ));
            }
        }
    }

    pub(super) unsafe fn set_privacy_webviews(&self, locked: bool) {
        for tab in &self.tabs {
            if let Some(controller) = &tab.controller {
                if locked && controller.SetIsVisible(false).is_ok() {
                    tab.web_visible.set(Some(false));
                }
                if let Some(view) = core(controller) {
                    configure_privacy_webview(&view, locked);
                }
            }
        }
    }
}
unsafe fn browser_menu(
    view: &ICoreWebView2,
    environment: &ICoreWebView2Environment9,
    items: &ICoreWebView2ContextMenuItemCollection,
    root_menu: &ICoreWebView2ContextMenuItemCollection,
    root: &std::path::Path,
    hwnd: HWND,
) -> Result<()> {
    let (clean, proxy) = APP.with(|state| {
        state
            .try_borrow()
            .ok()
            .and_then(|state| {
                state
                    .as_ref()
                    .map(|app| (app.clean, app.preferences.proxy.enabled))
            })
            .unwrap_or_default()
    });
    let toggle_clean = menu_action(
        environment,
        if clean {
            w!("退出极简模式")
        } else {
            w!("进入极简模式")
        },
        hwnd,
        CLEAN,
    )?;
    let separator = environment.CreateContextMenuItem(
        w!(""),
        None,
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
    )?;
    root_menu.InsertValueAtIndex(0, &separator)?;
    root_menu.InsertValueAtIndex(0, &toggle_clean)?;
    let proxy_toggle = menu_action(
        environment,
        if proxy {
            w!("禁用代理")
        } else {
            w!("启用代理")
        },
        hwnd,
        PROXY_TOGGLE,
    )?;
    items.InsertValueAtIndex(0, &proxy_toggle)?;
    let proxy_settings = menu_action(environment, w!("代理地址设置…"), hwnd, PROXY_SETTINGS)?;
    items.InsertValueAtIndex(1, &proxy_settings)?;
    let mut source = PWSTR::null();
    view.Source(&mut source)?;
    let url = CoTaskMemPWSTR::from(source).to_string();
    if !basic_auth::has_saved(root, &url) {
        return Ok(());
    }
    let item = environment.CreateContextMenuItem(
        w!("清除本站保存的登录"),
        None,
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
    )?;
    let root = root.to_owned();
    item.add_CustomItemSelected(
        &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
            if privacy::locked() {
                return Ok(());
            }
            if let Err(error) = basic_auth::forget(&root, &url) {
                show_error(
                    hwnd,
                    &Error::new(E_FAIL, format!("无法清除登录信息：{error}")),
                );
            }
            Ok(())
        })),
        &mut 0,
    )?;
    let mut count = 0;
    items.Count(&mut count)?;
    items.InsertValueAtIndex(count, &item)
}

unsafe fn menu_action(
    environment: &ICoreWebView2Environment9,
    label: PCWSTR,
    hwnd: HWND,
    action: usize,
) -> Result<ICoreWebView2ContextMenuItem> {
    let item = environment.CreateContextMenuItem(
        label,
        None,
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
    )?;
    item.add_CustomItemSelected(
        &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
            PostMessageW(Some(hwnd), ACTION, WPARAM(action), LPARAM(0))
        })),
        &mut 0,
    )?;
    Ok(item)
}

pub(super) unsafe fn dismiss_tab_menus() {
    navigation_history::invalidate();
    tray_menu::dismiss_tab_menus();
}

pub(super) unsafe fn tab_menu(hwnd: HWND, id: usize, anchor: tray_menu::Anchor) {
    if !APP.with_borrow(|state| {
        state
            .as_ref()
            .is_some_and(|app| app.tabs.iter().any(|tab| tab.id == id))
    }) {
        return;
    }
    dismiss_tab_menus();
    use tray_menu::Item;
    let items = vec![
        Item::command("刷新标签页", 1),
        Item::command("复制标签页", 2),
        Item::command("关闭标签页", 3),
        Item::command("关闭其他标签页", 4),
        Item::command("用新窗口打开", 5),
        Item::command("关闭右侧标签页", 6),
    ];
    tray_menu::open(
        hwnd,
        tray_menu::Menu::Tab,
        Some(anchor),
        items,
        move |action, _| {
            mutate(|app| {
                if !app.visible || app.locked {
                    return;
                }
                let Some(index) = app.tabs.iter().position(|tab| tab.id == id) else {
                    return;
                };
                match action {
                    1 => {
                        app.tabs[index].with_view(|view| {
                            let _ = view.Reload();
                        });
                    }
                    2 => app.new_tab(app.tabs[index].session_url(), false),
                    3 => app.close_tab(index),
                    4 | 6 => {
                        let start = if action == 6 { index + 1 } else { 0 };
                        for other in (start..app.tabs.len()).rev() {
                            if other != index {
                                app.close_tab(other);
                            }
                        }
                    }
                    5 => {
                        let result = app.instance_command().and_then(|mut command| {
                            command.args([
                                "--url",
                                &app.tabs[index].session_url(),
                                "--open",
                                "--no-instance-hotkey",
                            ]);
                            app.window_arguments(&mut command);
                            command.spawn()
                        });
                        if let Err(error) = result {
                            show_error(hwnd, &Error::new(E_FAIL, error.to_string()));
                        }
                    }
                    _ => {}
                }
            });
        },
    );
}

impl Tab {
    fn is_start_page(&self) -> bool {
        self.url == preferences::START_PAGE
            || (self.url == "about:blank" && self.target == preferences::START_PAGE)
    }

    pub(super) unsafe fn close(self) {
        if let Some(runtime) = &self.scripts {
            runtime.cancel_requests();
        }
        if let Some(controller) = self.controller {
            let _ = controller.Close();
        }
    }

    unsafe fn apply_zoom(&self, mobile: bool) {
        if self.popup.is_some() {
            return;
        }
        if let Some(controller) = &self.controller {
            if let Some(view) = core(controller) {
                let _ = page_display::zoom(controller, &view, mobile, self.zoom);
            }
        }
    }

    pub(super) unsafe fn with_view(&self, action: impl FnOnce(&ICoreWebView2) + 'static) {
        let Some(view) = self.controller.as_ref().and_then(core) else {
            return;
        };
        if let Some(runtime) = &self.scripts {
            let _ = runtime.prepare(&view, action);
        } else {
            action(&view);
        }
    }

    unsafe fn navigate(&self, target: String, hwnd: HWND) {
        if !self.started {
            return;
        }
        self.with_view(move |view| {
            if let Err(error) = navigate(view, &target) {
                show_error(hwnd, &error);
            }
        });
    }

    pub(super) fn page_details(&self) -> (String, String) {
        self.controller
            .as_ref()
            .and_then(core)
            .map(|view| unsafe { page_details(&view) })
            .unwrap_or_else(|| (self.target.clone(), String::new()))
    }

    pub(super) fn session_url(&self) -> String {
        let url = self
            .controller
            .as_ref()
            .and_then(core)
            .and_then(|view| unsafe {
                let mut source = PWSTR::null();
                view.Source(&mut source).ok()?;
                Some(CoTaskMemPWSTR::from(source).to_string())
            })
            // The controller may still report about:blank while its initial URL is loading.
            .filter(|url| !url.is_empty() && url != "about:blank")
            .unwrap_or_else(|| self.target.clone());
        if state::is_session_url(&url) {
            url
        } else {
            "about:blank".into()
        }
    }

    pub(super) fn group_url(&self) -> String {
        let url = self.session_url();
        if data::is_http_url(&url) {
            url
        } else {
            preferences::START_PAGE.to_owned()
        }
    }
}

fn displayed_url(url: &str) -> &str {
    if matches!(
        url,
        "about:blank" | preferences::START_PAGE | preferences::BLANK_PAGE
    ) {
        ""
    } else {
        url
    }
}

unsafe fn page_details(view: &ICoreWebView2) -> (String, String) {
    let (mut source, mut title) = (PWSTR::null(), PWSTR::null());
    let _ = view.Source(&mut source);
    let _ = view.DocumentTitle(&mut title);
    (
        CoTaskMemPWSTR::from(source).to_string(),
        CoTaskMemPWSTR::from(title).to_string(),
    )
}

unsafe fn navigate(view: &ICoreWebView2, target: &str) -> Result<()> {
    let url = match target {
        preferences::BLANK_PAGE => "about:blank",
        "about:blank" => preferences::START_PAGE,
        target => target,
    };
    view.Navigate(&HSTRING::from(url))
}

unsafe fn attach_start_page(view: &ICoreWebView2) -> Result<()> {
    let environment = view.cast::<ICoreWebView2_2>()?.Environment()?;
    // Keep an ordinary history entry for the start surface, which is rendered by Tauri.
    view.AddWebResourceRequestedFilter(
        w!("https://traychrome.invalid/*"),
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
    )?;
    view.add_WebResourceRequested(
        &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            args.Request()?.Uri(&mut uri)?;
            if CoTaskMemPWSTR::from(uri).to_string() == preferences::START_PAGE {
                let html = "<!doctype html><meta charset=utf-8><title>新标签页</title>".as_bytes();
                let stream =
                    SHCreateMemStream(Some(html)).ok_or_else(|| Error::from(E_OUTOFMEMORY))?;
                let response = environment.CreateWebResourceResponse(
                    &stream,
                    200,
                    w!("OK"),
                    w!("Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'"),
                )?;
                args.SetResponse(&response)?;
            }
            Ok(())
        })),
        &mut 0,
    )
}

fn core(controller: &ICoreWebView2Controller) -> Option<ICoreWebView2> {
    unsafe { controller.CoreWebView2().ok() }
}

fn address_target(input: &str, engine: SearchEngine) -> String {
    if input.is_empty() {
        return "about:blank".into();
    }
    let scheme = input
        .split_once(':')
        .map(|(head, _)| head.to_ascii_lowercase());
    if matches!(scheme.as_deref(), Some("https" | "http" | "about" | "file")) {
        return input.into();
    }
    let host = input.split('/').next().unwrap_or(input);
    if !input.chars().any(char::is_whitespace)
        && !input.contains("://")
        && (host.contains('.')
            || host == "localhost"
            || host.starts_with("localhost:")
            || host.starts_with('['))
    {
        return format!("https://{input}");
    }
    let mut query = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            query.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(query, "%{byte:02X}");
        }
    }
    format!("{}{query}", engine.query_prefix())
}
