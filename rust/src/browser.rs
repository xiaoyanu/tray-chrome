use super::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoTaskMemPWSTR,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, ExecuteScriptCompletedHandler,
    Microsoft::Web::WebView2::Win32::*, NewWindowRequestedEventHandler, SourceChangedEventHandler,
};
use windows::{
    core::{Interface, BOOL, PWSTR},
    Win32::UI::Controls::EM_SETSEL,
};

pub(super) struct Toolbar {
    pub address: HWND,
    pub lock: HWND,
    pub opacity: HWND,
    add: HWND,
    close: HWND,
    back: HWND,
    forward: HWND,
    reload: HWND,
    go: HWND,
}

pub(super) struct Tab {
    id: usize,
    button: HWND,
    target: String,
    pub controller: Option<ICoreWebView2Controller>,
    muted_before_boss: Option<bool>,
}

pub(super) unsafe fn begin(
    hwnd: HWND,
    profile: PCWSTR,
    targets: Vec<String>,
    active: usize,
) -> Result<()> {
    let handler =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, env| {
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
                Err(error) => show_error(hwnd, &error),
            }
            Ok(())
        }));
    CreateCoreWebView2EnvironmentWithOptions(None, profile, None, &handler)
}

impl Toolbar {
    pub(super) unsafe fn create(hwnd: HWND, instance: HINSTANCE) -> Result<Self> {
        let button = |label, id| {
            control(
                hwnd,
                instance,
                w!("BUTTON"),
                label,
                id,
                0,
                WINDOW_EX_STYLE(0),
            )
        };
        Ok(Self {
            add: button(w!("+"), NEW)?,
            close: button(w!("Close"), CLOSE)?,
            back: button(w!("Back"), BACK)?,
            forward: button(w!("Next"), FORWARD)?,
            reload: button(w!("Reload"), RELOAD)?,
            address: control(
                hwnd,
                instance,
                w!("EDIT"),
                w!(""),
                ADDRESS,
                ES_AUTOHSCROLL as u32,
                WS_EX_CLIENTEDGE,
            )?,
            go: button(w!("Go"), GO)?,
            opacity: button(w!("100%"), OPACITY)?,
            lock: button(w!("Pass input"), LOCK)?,
        })
    }
}

unsafe fn control(
    hwnd: HWND,
    instance: HINSTANCE,
    class: PCWSTR,
    label: PCWSTR,
    id: usize,
    flags: u32,
    exstyle: WINDOW_EX_STYLE,
) -> Result<HWND> {
    let handle = CreateWindowExW(
        exstyle,
        class,
        label,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(flags),
        0,
        0,
        1,
        1,
        Some(hwnd),
        Some(HMENU(id as *mut _)),
        Some(instance),
        None,
    )?;
    let font = GetStockObject(DEFAULT_GUI_FONT);
    SendMessageW(
        handle,
        WM_SETFONT,
        Some(WPARAM(font.0 as usize)),
        Some(LPARAM(1)),
    );
    Ok(handle)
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
                self.address_focus = true;
                self.restore_focus();
            }
            GO => {
                let mut input = vec![0; GetWindowTextLengthW(self.toolbar.address) as usize + 1];
                let length = GetWindowTextW(self.toolbar.address, &mut input) as usize;
                let value = String::from_utf16_lossy(&input[..length]);
                let target = address_target(value.trim());
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    if let Some(view) = tab.controller.as_ref().and_then(core) {
                        if let Err(error) = view.Navigate(&HSTRING::from(&target)) {
                            show_error(self.hwnd, &error);
                            return;
                        }
                    }
                    tab.target = target;
                    self.address_focus = false;
                    self.restore_focus();
                }
            }
            BACK | FORWARD | RELOAD => {
                if let Some(view) = self.active_core() {
                    let _ = match action {
                        BACK => view.GoBack(),
                        FORWARD => view.GoForward(),
                        _ => view.Reload(),
                    };
                    self.address_focus = false;
                    self.restore_focus();
                }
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
        let id = self.next_tab;
        self.next_tab += 1;
        let hwnd = self.hwnd;
        let button = match control(
            hwnd,
            self.instance,
            w!("BUTTON"),
            w!("New tab"),
            id,
            (BS_AUTOCHECKBOX | BS_PUSHLIKE) as u32,
            WINDOW_EX_STYLE(0),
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
        });
        self.switch_tab(self.tabs.len() - 1, focus_address);
        let handler =
            CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, value| {
                let ready = result.and_then(|_| value.ok_or_else(|| Error::from(E_POINTER)));
                mutate(|app| match ready {
                    Ok(controller) => {
                        if let Err(error) = app.initialize_tab(id, controller) {
                            show_error(hwnd, &error);
                        }
                    }
                    Err(error) => show_error(hwnd, &error),
                });
                Ok(())
            }));
        if let Err(error) = environment.CreateCoreWebView2Controller(hwnd, &handler) {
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
        settings.SetIsWebMessageEnabled(false)?;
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
                PostMessageW(Some(hwnd), TAB_DETAILS, WPARAM(id), LPARAM(0))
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
        self.tabs[index].controller = Some(controller);
        if self.boss_hidden {
            self.mute_tabs(true);
        }
        self.layout();
        view.Navigate(&HSTRING::from(&self.tabs[index].target))?;
        if self.visible && index == self.active && !self.locked {
            self.restore_focus();
        }
        Ok(())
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
        if let Some(controller) = tab.controller {
            let _ = controller.Close();
        }
        let _ = DestroyWindow(tab.button);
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
        self.address_focus = focus_address;
        self.refresh_tab(self.tabs[index].id, true);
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
        if self.address_focus {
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

    pub(super) unsafe fn layout(&self) {
        let mut client = RECT::default();
        let _ = GetClientRect(self.hwnd, &mut client);
        let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
        let px = |value| value * dpi / 96;
        let gap = px(6);
        let row = px(32);
        let band = row * 2 + gap * 3;
        let width = client.right;
        let toolbar = &self.toolbar;
        let count = self.tabs.len().max(1) as i32;
        let max_tabs_width = width - px(98);
        let tab_width = ((max_tabs_width - gap) / count).clamp(px(48), px(180));
        let visible_tabs = ((max_tabs_width - gap) / tab_width).max(1) as usize;
        let first_visible = (self.active + 1).saturating_sub(visible_tabs);
        let mut x = gap;
        for (index, tab) in self.tabs.iter().enumerate() {
            let fits = (first_visible..first_visible + visible_tabs).contains(&index);
            let _ = ShowWindow(tab.button, if fits { SW_SHOWNOACTIVATE } else { SW_HIDE });
            if fits {
                let _ = MoveWindow(tab.button, x, gap, tab_width - gap, row, true);
                x += tab_width;
            }
            SendMessageW(
                tab.button,
                BM_SETCHECK,
                Some(WPARAM(usize::from(index == self.active))),
                None,
            );
            if let Some(controller) = &tab.controller {
                let bounds = RECT {
                    left: 0,
                    top: band,
                    right: width,
                    bottom: client.bottom.max(band),
                };
                let _ = controller.SetBounds(bounds);
                let _ = controller
                    .SetIsVisible(self.visible && index == self.active && client.bottom > band);
            }
        }
        let _ = MoveWindow(toolbar.add, x, gap, px(30), row, true);
        let _ = MoveWindow(toolbar.close, x + px(34), gap, px(52), row, true);
        let mut x = gap;
        let y = row + gap * 2;
        for (control, w) in [
            (toolbar.back, 46),
            (toolbar.forward, 46),
            (toolbar.reload, 54),
        ] {
            let _ = MoveWindow(control, x, y, px(w), row, true);
            x += px(w) + gap;
        }
        let address_width = (width - x - px(187)).max(px(25));
        let _ = MoveWindow(
            toolbar.address,
            x,
            y + px(3),
            address_width,
            row - px(6),
            true,
        );
        x += address_width + gap;
        for (control, w) in [(toolbar.go, 38), (toolbar.opacity, 51), (toolbar.lock, 80)] {
            let _ = MoveWindow(control, x, y, px(w), row, true);
            x += px(w) + gap;
        }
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

unsafe extern "system" fn tab_subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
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

impl Tab {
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
