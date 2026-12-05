use super::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoTaskMemPWSTR,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    CustomItemSelectedEventHandler, DocumentTitleChangedEventHandler,
    ExecuteScriptCompletedHandler, FindStartCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, NewWindowRequestedEventHandler, SourceChangedEventHandler,
    ZoomFactorChangedEventHandler,
};
use windows::{
    core::{Interface, BOOL, PWSTR},
    Win32::UI::Controls::EM_SETSEL,
};

pub(super) struct Tab {
    id: usize,
    button: HWND,
    target: String,
    pub controller: Option<ICoreWebView2Controller>,
    muted_before_boss: Option<bool>,
    scripts: Option<userscripts::Runtime>,
    pub zoom: f64,
    desktop_ua: HSTRING,
    zoom_site: Option<String>,
    started: bool,
    mode_in_flight: bool,
    reload_for_mode: bool,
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
                Ok(env) => mutate(|app| {
                    app.environment = Some(env);
                    let focus_address = app.address_focus;
                    for target in targets {
                        app.new_tab(target, false);
                    }
                    if !app.tabs.is_empty() {
                        app.switch_tab(active.min(app.tabs.len() - 1), focus_address);
                    }
                }),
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

impl App {
    pub(super) unsafe fn browser_action(&mut self, action: usize) {
        match action {
            NEW => self.new_tab("about:blank".into(), true),
            CLOSE => self.close_tab(self.active),
            REOPEN => {
                if let Some(url) = self.closed_tabs.pop() {
                    self.new_tab(url, false);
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
            FIND => self.find_in_page(),
            GO => {
                let mut input = vec![0; GetWindowTextLengthW(self.toolbar.address) as usize + 1];
                let length = GetWindowTextW(self.toolbar.address, &mut input) as usize;
                let value = String::from_utf16_lossy(&input[..length]);
                self.navigate_active(address_target(value.trim()));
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
        let Some(environment) = self.environment.clone() else {
            return;
        };
        if focus_address {
            self.reveal_chrome();
        }
        let id = self.next_tab;
        self.next_tab += 1;
        let hwnd = self.hwnd;
        let button = match ui::control(
            hwnd,
            self.instance,
            w!("BUTTON"),
            w!("新标签页"),
            id,
            BS_OWNERDRAW as u32,
        ) {
            Ok(button) => button,
            Err(error) => return show_error(hwnd, &error),
        };
        let _ = SetWindowSubclass(button, Some(tab_subclass), id, hwnd.0 as usize);
        self.tabs.push(Tab {
            id,
            button,
            target,
            controller: None,
            muted_before_boss: None,
            scripts: None,
            zoom: self.preferences.default_zoom,
            desktop_ua: HSTRING::new(),
            zoom_site: None,
            started: false,
            mode_in_flight: false,
            reload_for_mode: false,
        });
        self.switch_tab(self.tabs.len() - 1, focus_address);
        let handler =
            CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, value| {
                let ready = result.and_then(|_| value.ok_or_else(|| Error::from(E_POINTER)));
                mutate(|app| match ready {
                    Ok(controller) => {
                        if let Err(error) = app.initialize_tab(id, controller) {
                            app.startup_error(&error);
                            show_error(hwnd, &error);
                        }
                    }
                    Err(error) => {
                        app.startup_error(&error);
                        show_error(hwnd, &error);
                    }
                });
                Ok(())
            }));
        if let Err(error) = environment.CreateCoreWebView2Controller(hwnd, &handler) {
            self.startup_error(&error);
            show_error(hwnd, &error);
        }
    }

    unsafe fn initialize_tab(
        &mut self,
        id: usize,
        controller: ICoreWebView2Controller,
    ) -> Result<()> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return controller.Close();
        };
        let view = controller.CoreWebView2()?;
        let settings = view.Settings()?;
        let mut desktop_ua = PWSTR::null();
        settings
            .cast::<ICoreWebView2Settings2>()?
            .UserAgent(&mut desktop_ua)?;
        let desktop_ua = HSTRING::from(CoTaskMemPWSTR::from(desktop_ua).to_string());
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        page_display::apply_theme(&controller, self.preferences.dark_theme)?;
        adblock::attach(&view, self.ad_filter.clone())?;
        basic_auth::attach(&view, self.data_root.clone(), self.hwnd)?;
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        let hwnd = self.hwnd;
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
                    if url.starts_with("https://") || url.starts_with("http://") {
                        args.SetHandled(true)?;
                        POPUPS.with(|queue| queue.borrow_mut().push(url));
                        PostMessageW(Some(hwnd), TAB_POPUP, WPARAM(0), LPARAM(0))?;
                    }
                }
                Ok(())
            })),
            &mut 0,
        )?;
        let root = self.data_root.clone();
        view.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |view, args| {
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
                        history::record(&root, url, title);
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
            Box::new(move |view, environment, menu| {
                auth_menu(view, environment, menu, &auth_root, hwnd)
            }),
        )?;
        self.tabs[index].scripts = Some(scripts);
        self.tabs[index].desktop_ua = desktop_ua;
        self.tabs[index].controller = Some(controller);
        if self.boss_hidden {
            self.mute_tabs(true);
        }
        self.layout();
        self.refresh_zoom(id, false);
        self.apply_mode(index)?;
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
        if !tab.started {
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

    pub(super) unsafe fn change_preferences(&mut self, updated: preferences::Preferences) {
        let mode_changed = updated.mobile != self.preferences.mobile;
        let zoom_changed = updated.default_zoom != self.preferences.default_zoom;
        let theme_changed = updated.dark_theme != self.preferences.dark_theme;
        let ad_changed = updated.adblock != self.preferences.adblock;
        let ad_enabled_changed = updated.adblock.enabled != self.preferences.adblock.enabled;
        self.preferences = updated;
        if theme_changed {
            let dark = self.preferences.dark_theme;
            ui::set_theme(dark);
            for controller in self.tabs.iter().filter_map(|tab| tab.controller.as_ref()) {
                let _ = page_display::apply_theme(controller, dark);
            }
            manager::change_theme(dark);
            let _ = RedrawWindow(
                Some(self.hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
        }
        if ad_changed {
            *self.ad_filter.borrow_mut() = adblock::Filter::new(&self.preferences.adblock);
            if ad_enabled_changed {
                for view in self
                    .tabs
                    .iter()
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
                if tab.zoom_site.is_none() {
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
                tab.zoom =
                    preferences::site_zoom(&self.data_root, site, self.preferences.default_zoom);
            }
        } else if tab.zoom_site.is_some() {
            tab.zoom = self.preferences.default_zoom;
        }
        tab.zoom_site = site;
        tab.apply_zoom(self.preferences.mobile);
        if index == self.active && GetFocus() != self.toolbar.zoom_input {
            self.update_zoom_input();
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

    pub(super) unsafe fn update_zoom_input(&self) {
        let value = HSTRING::from(preferences::zoom_text(self.page_zoom()));
        let _ = SetWindowTextW(self.toolbar.zoom_input, &value);
    }

    pub(super) unsafe fn set_page_zoom(&mut self, factor: f64) {
        let Some(current) = self.tabs.get(self.active) else {
            return;
        };
        let site = preferences::site(&current.session_url());
        if let Some(site) = &site {
            if let Err(error) = preferences::save_zoom(&self.data_root, site.clone(), factor) {
                show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                return;
            }
        }
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if index == self.active
                || (site.is_some() && preferences::site(&tab.session_url()) == site)
            {
                tab.zoom = factor;
                tab.zoom_site = site.clone();
                tab.apply_zoom(self.preferences.mobile);
            }
        }
        self.update_zoom_input();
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

    pub(super) unsafe fn replace_tabs(&mut self, targets: Vec<String>) {
        for tab in self.tabs.drain(..) {
            tab.close();
        }
        for target in targets {
            self.new_tab(target, false);
        }
        if !self.tabs.is_empty() {
            self.switch_tab(0, false);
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
        let tab = self.tabs.remove(index);
        let url = tab.session_url();
        if url != "about:blank" {
            const MAX_CLOSED_TABS: usize = 20;
            if self.closed_tabs.len() == MAX_CLOSED_TABS {
                self.closed_tabs.remove(0);
            }
            self.closed_tabs.push(url);
        }
        tab.close();
        if self.tabs.is_empty() {
            self.new_tab("about:blank".into(), true);
        } else {
            let active = if index < self.active {
                self.active - 1
            } else {
                self.active
            };
            self.switch_tab(active.min(self.tabs.len() - 1), false);
        }
    }

    unsafe fn switch_tab(&mut self, index: usize, focus_address: bool) {
        self.active = index;
        instances::schedule(self.hwnd);
        self.address_focus = focus_address;
        self.refresh_tab(self.tabs[index].id, true);
        self.refresh_zoom(self.tabs[index].id, true);
        self.update_zoom_input();
        self.layout();
        if self.visible && !self.locked {
            self.restore_focus();
        }
    }

    pub(super) unsafe fn refresh_tab(&mut self, id: usize, selected: bool) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = &self.tabs[index];
        let view = tab.controller.as_ref().and_then(core);
        if let Some(view) = &view {
            let mut title = PWSTR::null();
            if view.DocumentTitle(&mut title).is_ok() {
                let title = CoTaskMemPWSTR::from(title).to_string();
                let caption: String = title.chars().take(54).collect();
                if !caption.is_empty() {
                    let _ = SetWindowTextW(tab.button, &HSTRING::from(caption));
                    let _ = InvalidateRect(Some(tab.button), None, false);
                }
            }
        }
        if index == self.active {
            let mut source = PWSTR::null();
            let url = match view {
                Some(view) if view.Source(&mut source).is_ok() => {
                    CoTaskMemPWSTR::from(source).to_string()
                }
                _ => tab.target.clone(),
            };
            let displayed = if url == "about:blank" { "" } else { &url };
            // Page title changes and a background tab load must not overwrite typed text.
            if selected || GetFocus() != self.toolbar.address {
                let _ = SetWindowTextW(self.toolbar.address, &HSTRING::from(displayed));
            }
        }
    }

    unsafe fn active_core(&self) -> Option<ICoreWebView2> {
        core(self.tabs.get(self.active)?.controller.as_ref()?)
    }

    pub(super) unsafe fn restore_focus(&self) {
        if self.address_focus && !self.clean {
            let _ = SetFocus(Some(self.toolbar.address));
            SendMessageW(
                self.toolbar.address,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(-1)),
            );
        } else if let Some(controller) = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.controller.as_ref())
        {
            let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    pub(super) unsafe fn on_move(&self) {
        for controller in self.tabs.iter().filter_map(|tab| tab.controller.as_ref()) {
            let _ = controller.NotifyParentWindowPositionChanged();
        }
    }

    unsafe fn drag_tab(&mut self, id: usize, point: POINT) {
        let Some((dragging, origin)) = self.tab_drag else {
            return;
        };
        let threshold = 6 * GetDpiForWindow(self.hwnd).max(96) as i32 / 96;
        if self.locked || dragging != id || (point.x - origin).abs() < threshold {
            return;
        }
        let Some(source) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let Some(destination) = self.tabs.iter().position(|tab| {
            if tab.id == id || !IsWindowVisible(tab.button).as_bool() {
                return false;
            }
            let mut rect = RECT::default();
            GetWindowRect(tab.button, &mut rect).is_ok() && PtInRect(&rect, point).as_bool()
        }) else {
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
        self.tab_drag = Some((id, point.x));
        self.layout();
    }

    pub(super) fn active_tab_id(&self) -> Option<usize> {
        self.tabs.get(self.active).map(|tab| tab.id)
    }

    unsafe fn reveal_chrome(&mut self) {
        if self.clean {
            self.clean = false;
            self.layout();
        }
    }

    unsafe fn find_in_page(&self) {
        let Some(view) = self.active_core() else {
            return;
        };
        let Some(environment) = &self.environment else {
            return;
        };
        let result = (|| {
            let find = view.cast::<ICoreWebView2_28>()?.Find()?;
            let options = environment
                .cast::<ICoreWebView2Environment15>()?
                .CreateFindOptions()?;
            find.Start(
                &options,
                &FindStartCompletedHandler::create(Box::new(|_| Ok(()))),
            )
        })();
        if let Err(error) = result {
            show_error(self.hwnd, &error);
        }
    }

    pub(super) unsafe fn layout(&self) {
        let mut client = RECT::default();
        let _ = GetClientRect(self.hwnd, &mut client);
        let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
        let px = |v| v * dpi / 96;
        let preview = self.opacity_preview.is_some();
        self.toolbar.update_fonts(dpi);
        let bands = ui::Bands::new(
            dpi,
            client.bottom,
            self.clean,
            self.tabs.len(),
            preview || self.zoom_open,
        );
        self.toolbar
            .arrange(client.right, &bands, self.clean, preview, self.zoom_open);
        let edge = bands.edge;
        let tabs_y = edge + bands.row;
        let tab_room = client.right - 2 * edge - bands.row;
        let width = (tab_room / self.tabs.len().max(1) as i32).clamp(px(68), px(180));
        let fit = (tab_room / width).max(1) as usize;
        let start = (self.active + 1).saturating_sub(fit);
        let show_tabs = bands.tab_height > 0;
        ui::place(
            self.toolbar.add,
            show_tabs,
            client.right - edge - bands.row,
            tabs_y,
            bands.row,
            bands.tab_height,
        );
        for (index, tab) in self.tabs.iter().enumerate() {
            let display = show_tabs && (start..start + fit).contains(&index);
            let x = edge + width * index.saturating_sub(start) as i32;
            ui::place(tab.button, display, x, tabs_y, width, bands.tab_height);
            if display {
                let _ = InvalidateRect(Some(tab.button), None, true);
            }
            if let Some(controller) = &tab.controller {
                let bounds = RECT {
                    left: edge,
                    top: bands.web_top,
                    right: (client.right - edge).max(edge),
                    bottom: bands.web_bottom,
                };
                let _ = controller.SetBounds(bounds);
                let _ = controller.SetIsVisible(
                    self.visible && index == self.active && bounds.bottom > bounds.top,
                );
            }
        }
        let _ = InvalidateRect(Some(self.hwnd), None, true);
    }

    pub(super) unsafe fn mute_tabs(&mut self, hide: bool) {
        const PAUSE: PCWSTR = w!("(()=>{const pause=d=>{d.querySelectorAll('video,audio').forEach(m=>m.pause());d.querySelectorAll('iframe').forEach(f=>{try{if(f.contentDocument)pause(f.contentDocument)}catch{}})};pause(document)})()");
        for tab in &mut self.tabs {
            let Some(view) = tab.controller.as_ref().and_then(core) else {
                continue;
            };
            let Ok(audio) = view.cast::<ICoreWebView2_8>() else {
                continue;
            };
            if hide && tab.muted_before_boss.is_none() {
                let mut muted = BOOL::default();
                if audio.IsMuted(&mut muted).is_ok() && audio.SetIsMuted(true).is_ok() {
                    tab.muted_before_boss = Some(muted.as_bool());
                }
                // Cross-origin frames are covered by tab mute. Pausing their playback needs frame event tracking.
                let done = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = view.ExecuteScript(PAUSE, &done);
            } else if !hide {
                if let Some(previous) = tab.muted_before_boss.take() {
                    let _ = audio.SetIsMuted(previous);
                }
            }
        }
    }
}

unsafe fn auth_menu(
    view: &ICoreWebView2,
    environment: &ICoreWebView2Environment9,
    items: &ICoreWebView2ContextMenuItemCollection,
    root: &std::path::Path,
    hwnd: HWND,
) -> Result<()> {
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

unsafe extern "system" fn tab_subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN | WM_MOUSEMOVE => {
            let mut point = POINT::default();
            if GetCursorPos(&mut point).is_ok() {
                if msg == WM_LBUTTONDOWN {
                    mutate(|app| app.tab_drag = Some((id, point.x)));
                } else if wparam.0 & 1 != 0 && GetCapture() == hwnd {
                    mutate(|app| app.drag_tab(id, point));
                }
            }
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => mutate(|app| app.tab_drag = None),
        _ => {}
    }
    if msg == WM_RBUTTONUP || msg == WM_CONTEXTMENU {
        let _ = PostMessageW(Some(HWND(data as *mut _)), TAB_MENU, WPARAM(id), LPARAM(0));
        return LRESULT(0);
    }
    if msg == WM_MBUTTONUP {
        let top = HWND(data as *mut _);
        mutate(|app| {
            if app.hwnd == top {
                if let Some(index) = app.tabs.iter().position(|tab| tab.id == id) {
                    app.close_tab(index);
                }
            }
        });
        return LRESULT(0);
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

pub(super) unsafe fn tab_menu(hwnd: HWND, id: usize) {
    let Some(button) = APP.with(|cell| {
        cell.borrow().as_ref().and_then(|app| {
            app.tabs
                .iter()
                .find(|tab| tab.id == id)
                .map(|tab| tab.button)
        })
    }) else {
        return;
    };
    let mut anchor = RECT::default();
    let _ = GetWindowRect(button, &mut anchor);
    let Ok(menu) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(menu, MF_STRING, 1, w!("刷新标签页"));
    let _ = AppendMenuW(menu, MF_STRING, 2, w!("复制标签页"));
    let _ = AppendMenuW(menu, MF_STRING, 3, w!("关闭标签页"));
    let _ = AppendMenuW(menu, MF_STRING, 4, w!("关闭其他标签页"));
    let action = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        anchor.left,
        anchor.bottom,
        Some(0),
        hwnd,
        None,
    )
    .0;
    let _ = DestroyMenu(menu);
    mutate(|app| {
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
            4 => {
                for other in (0..app.tabs.len()).rev() {
                    if other != index {
                        app.close_tab(other);
                    }
                }
            }
            _ => {}
        }
    });
}

impl Tab {
    pub(super) unsafe fn close(self) {
        if let Some(runtime) = &self.scripts {
            runtime.cancel_requests();
        }
        if let Some(controller) = self.controller {
            let _ = controller.Close();
        }
        let _ = DestroyWindow(self.button);
    }

    unsafe fn apply_zoom(&self, mobile: bool) {
        if let Some(controller) = &self.controller {
            if let Some(view) = core(controller) {
                let _ = page_display::zoom(controller, &view, mobile, self.zoom);
            }
        }
    }

    unsafe fn with_view(&self, action: impl FnOnce(&ICoreWebView2) + 'static) {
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
            .filter(|url| !url.is_empty() && (url != "about:blank" || self.target == "about:blank"))
            .unwrap_or_else(|| self.target.clone());
        if state::is_session_url(&url) {
            url
        } else {
            "about:blank".into()
        }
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
    if matches!(target, "about:blank" | "https://traychrome.invalid/") {
        let page = include_str!("../../Resources/start-page.html")
            .replace(" autofocus required", " required");
        view.NavigateToString(&HSTRING::from(page))
    } else {
        view.Navigate(&HSTRING::from(target))
    }
}

fn core(controller: &ICoreWebView2Controller) -> Option<ICoreWebView2> {
    unsafe { controller.CoreWebView2().ok() }
}

fn address_target(input: &str) -> String {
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
    format!("https://www.google.com/search?q={query}")
}
