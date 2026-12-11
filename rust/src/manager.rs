use super::*;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::{Mutex, OnceLock},
};
use tauri::{
    webview::NewWindowResponse, Manager, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use webview2_com::{CoTaskMemPWSTR, ProcessFailedEventHandler};
use windows::core::Interface;

pub(super) const REQUEST: u32 = WM_APP + 42;
const FILE_DIALOG: u32 = WM_APP + 41;
pub(super) const CAPTURE_LOST: u32 = WM_APP + 44;
const CLASS: &str = "TrayChromeRustManager";
const SHADOW_GUTTER: i32 = 40;
const TITLE_HEIGHT: f64 = 30.0;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Panel {
    Bookmarks,
    History,
    Settings,
    Groups,
}

impl Panel {
    fn page(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks",
            Self::History => "history",
            Self::Settings => "scripts",
            Self::Groups => "groups",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Bookmarks => "书签管理器",
            Self::History => "历史记录",
            Self::Settings => "设置",
            Self::Groups => "App 组管理",
        }
    }
}

struct Window {
    hwnd: HWND,
    generation: u64,
    view: WebviewWindow,
    install: Option<String>,
    bookmark_edit: Option<String>,
    settings_tab: SettingsTab,
    ready: bool,
    latest_capture: u64,
    bookmark_stamp: Option<(std::time::SystemTime, u64)>,
}

#[derive(Clone, Copy)]
enum SettingsTab {
    Window,
    Appearance,
    Scripts,
    Browser,
    Ads,
    Privacy,
}

impl SettingsTab {
    fn id(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Appearance => "appearance",
            Self::Scripts => "scripts",
            Self::Browser => "browser",
            Self::Ads => "ads",
            Self::Privacy => "privacy",
        }
    }
}

thread_local! {
    static WINDOWS: RefCell<HashMap<Panel, Window>> = RefCell::default();
    static FILE_REQUESTS: RefCell<Vec<FileRequest>> = const { RefCell::new(Vec::new()) };
    static INBOX: RefCell<Vec<(String, Request)>> = const { RefCell::new(Vec::new()) };
    static NEXT_WINDOW: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Deserialize)]
pub(super) struct Request {
    id: u32,
    op: String,
    #[serde(default)]
    args: Value,
}

struct FileRequest {
    panel: Panel,
    generation: u64,
    hwnd: HWND,
    id: u32,
    op: String,
}

struct Reply {
    panel: Panel,
    generation: u64,
    id: u32,
    result: io::Result<Value>,
    refresh_scripts: bool,
    finish_group: bool,
}

static REPLIES: OnceLock<Mutex<Vec<Reply>>> = OnceLock::new();

pub(super) unsafe fn open(panel: Panel, install: Option<String>) {
    open_at(panel, install, SettingsTab::Scripts);
}

pub(super) unsafe fn edit_bookmark(id: String) {
    open(Panel::Bookmarks, None);
    let ready = WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let Some(window) = windows.get_mut(&Panel::Bookmarks) else {
            return false;
        };
        if !window.ready {
            window.bookmark_edit = Some(id.clone());
        }
        window.ready
    });
    if ready {
        post(Panel::Bookmarks, json!({"event":"bookmark_edit", "id":id}));
    }
}

fn bookmark_stamp(root: &Path) -> Option<(std::time::SystemTime, u64)> {
    let metadata = std::fs::metadata(root.join(bookmarks::FILE_NAME)).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

pub(super) unsafe fn bookmarks_changed(root: &Path) {
    let changed = WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let Some(window) = windows.get_mut(&Panel::Bookmarks) else {
            return false;
        };
        let next = bookmark_stamp(root);
        std::mem::replace(&mut window.bookmark_stamp, next) != next && window.ready
    });
    if changed {
        post(Panel::Bookmarks, json!({"event":"bookmarks_changed"}));
    }
}

pub(super) unsafe fn open_window_settings() {
    open_at(Panel::Settings, None, SettingsTab::Window);
}

pub(super) unsafe fn open_icon_settings() {
    open_at(Panel::Settings, None, SettingsTab::Appearance);
    if WINDOWS.with(|windows| {
        windows
            .borrow()
            .get(&Panel::Settings)
            .is_some_and(|window| window.ready)
    }) {
        post(Panel::Settings, json!({"event":"icon_settings"}));
    }
}

pub(super) unsafe fn open_browser_settings() {
    open_at(Panel::Settings, None, SettingsTab::Browser);
}

pub(super) unsafe fn open_ad_settings() {
    open_at(Panel::Settings, None, SettingsTab::Ads);
}

unsafe fn open_at(panel: Panel, install: Option<String>, settings_tab: SettingsTab) {
    if privacy::locked() {
        return;
    }
    if let Some((hwnd, ready)) = WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let existing = windows.get_mut(&panel)?;
        if install.is_some() {
            existing.install = install.clone();
        }
        existing.settings_tab = settings_tab;
        Some((existing.hwnd, existing.ready))
    }) {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
        if panel == Panel::Settings && ready {
            show_settings_tab(panel);
        }
        return;
    }
    let Some((main, root, environment, dark)) = APP.with(|state| {
        let state = state.borrow();
        let app = state.as_ref()?;
        Some((
            app.chrome.window.clone(),
            app.data_root.clone(),
            app.environment.clone()?,
            app.preferences.dark_theme,
        ))
    }) else {
        return;
    };
    let result = create(
        panel,
        &main,
        environment,
        &root,
        install,
        settings_tab,
        dark,
    );
    if let Err(err) = result {
        show_error(HWND::default(), &err);
    }
}

fn create(
    panel: Panel,
    main: &tauri::Window,
    environment: ICoreWebView2Environment,
    root: &Path,
    install: Option<String>,
    settings_tab: SettingsTab,
    dark: bool,
) -> Result<()> {
    let generation = NEXT_WINDOW.with(|sequence| {
        let next = sequence.get() + 1;
        sequence.set(next);
        next
    });
    let label = format!("manager-{}-{generation}", panel.page());
    let context = json!({
        "panel":panel.page(), "dark":dark, "tab":settings_tab.id(), "title":panel.title(),
        "radius":corners::radius(), "gutter":SHADOW_GUTTER, "titleHeight":TITLE_HEIGHT
    });
    let extra_width = f64::from(SHADOW_GUTTER) * 2.0;
    let extra_height = extra_width + TITLE_HEIGHT;
    let owner = main.hwnd().map_err(chrome::error)?;
    let view = WebviewWindowBuilder::new(
        main.app_handle(),
        label,
        WebviewUrl::App("manager.html".into()),
    )
    .title(panel.title())
    .window_classname(CLASS)
    .owner_raw(owner)
    .inner_size(820.0 + extra_width, 620.0 + extra_height)
    .min_inner_size(360.0 + extra_width, 320.0 + extra_height)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .visible(false)
    .center()
    .theme(chrome::window_theme(dark))
    .with_environment(environment)
    .data_directory(root.join("WebView2"))
    .incognito(true)
    .browser_accelerator_keys(false)
    .disable_drag_drop_handler()
    .devtools(false)
    .initialization_script(format!("window.trayChromeManager = {context};"))
    .on_navigation(|url| {
        url.origin().ascii_serialization() == "http://tauri.localhost"
            && url.path() == "/manager.html"
    })
    .on_new_window(|_, _| NewWindowResponse::Deny)
    .build()
    .map_err(chrome::error)?;
    mutate(|app| {
        let current_dark = app.preferences.dark_theme;
        if current_dark != dark {
            let _ = view.set_theme(chrome::window_theme(current_dark));
        }
        set_webview_color_scheme(&view, current_dark);
        unsafe { app.reapply_page_color_scheme() };
    });
    let hwnd = view.hwnd().map_err(chrome::error)?;
    if !unsafe { SetWindowSubclass(hwnd, Some(window_proc), 1, 0) }.as_bool() {
        let error = Error::from_thread();
        let _ = view.destroy();
        return Err(error);
    }
    if let Err(error) = unsafe { window_mouse::passthrough::attach_manager(hwnd, SHADOW_GUTTER) } {
        let _ = view.destroy();
        return Err(error);
    }
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_APPWINDOW.0 as isize);
    }
    let capture_panel = matches!(panel, Panel::Settings | Panel::Groups);
    let owner_raw = owner.0 as usize;
    if capture_panel {
        if let Err(error) =
            view.with_webview(move |view| unsafe {
                let result =
                    view.controller().CoreWebView2().and_then(|core| {
                        core.add_ProcessFailed(
                    &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()); };
                        let mut kind = Default::default();
                        args.ProcessFailedKind(&mut kind)?;
                        use webview2_com::Microsoft::Web::WebView2::Win32::*;
                        if matches!(kind, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                            | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                            | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE)
                        {
                            capture_lost(owner_raw, generation);
                        }
                        Ok(())
                    })),
                    &mut 0,
                )
                    });
                if let Err(error) = result {
                    diagnostics::write(format_args!(
                        "Could not watch manager WebView2 process: {error}"
                    ));
                }
            })
        {
            diagnostics::write(format_args!("Could not access manager WebView2: {error}"));
        }
    }
    view.on_window_event(move |event| match event {
        WindowEvent::Destroyed => {
            if capture_panel {
                capture_lost(owner_raw, generation);
            }
            WINDOWS.with(|windows| {
                let mut windows = windows.borrow_mut();
                if windows
                    .get(&panel)
                    .is_some_and(|window| window.generation == generation)
                {
                    windows.remove(&panel);
                }
            });
            FILE_REQUESTS.with(|queue| {
                queue
                    .borrow_mut()
                    .retain(|request| request.generation != generation);
            });
        }
        WindowEvent::Focused(false) if capture_panel => capture_lost(owner_raw, generation),
        WindowEvent::Focused(true) if panel == Panel::Groups && current(panel, generation) => {
            post(panel, json!({"event":"groups_activated"}));
        }
        _ => {}
    });
    WINDOWS.with(|windows| {
        windows.borrow_mut().insert(
            panel,
            Window {
                hwnd,
                view,
                generation,
                install,
                bookmark_edit: None,
                settings_tab,
                ready: false,
                latest_capture: 0,
                bookmark_stamp: (panel == Panel::Bookmarks)
                    .then(|| bookmark_stamp(root))
                    .flatten(),
            },
        );
    });
    Ok(())
}

#[tauri::command]
pub(super) fn manager_request(
    webview: Webview,
    request: Request,
) -> std::result::Result<(), String> {
    let label = webview.label();
    if !label.starts_with("manager-") || webview.window().label() != label {
        return Err("Invalid manager webview".into());
    }
    let label = label.to_owned();
    let hwnd = webview
        .get_window("main")
        .ok_or("Browser window unavailable")?
        .hwnd()
        .map_err(|error| error.to_string())?
        .0 as usize;
    webview
        .run_on_main_thread(move || {
            INBOX.with(|queue| {
                let mut queue = queue.borrow_mut();
                let pending = queue.is_empty();
                queue.push((label, request));
                if pending
                    && unsafe {
                        PostMessageW(Some(HWND(hwnd as *mut _)), REQUEST, WPARAM(0), LPARAM(0))
                    }
                    .is_err()
                {
                    queue.clear();
                }
            })
        })
        .map_err(|error| error.to_string())
}

pub(super) unsafe fn dispatch_requests() {
    let Some(root) = APP.with(|state| state.borrow().as_ref().map(|app| app.data_root.clone()))
    else {
        return;
    };
    let requests = INBOX.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    for (label, request) in requests {
        if privacy::locked() {
            break;
        }
        let target = WINDOWS.with(|windows| {
            windows.borrow().iter().find_map(|(&panel, window)| {
                (window.view.label() == label).then_some((panel, window.generation, window.hwnd))
            })
        });
        if let Some((panel, generation, hwnd)) = target {
            dispatch(panel, generation, hwnd.0 as usize, root.clone(), request);
        }
    }
}

fn current(panel: Panel, generation: u64) -> bool {
    WINDOWS.with(|windows| {
        windows
            .borrow()
            .get(&panel)
            .is_some_and(|window| window.generation == generation)
    })
}

fn post(panel: Panel, json: Value) {
    let view = WINDOWS.with(|windows| windows.borrow().get(&panel).map(|w| w.view.clone()));
    if let Some(view) = view {
        if let Err(error) = view.eval(format!("receiveManager({json})")) {
            diagnostics::write(format_args!("Unable to update manager: {error}"));
        }
    }
}

unsafe fn show_settings_tab(panel: Panel) {
    let Some((settings_tab, url)) = WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let window = windows.get_mut(&panel)?;
        Some((window.settings_tab, window.install.take()))
    }) else {
        return;
    };
    post(
        panel,
        json!({"event":"settings_tab","tab":settings_tab.id(), "icon": matches!(settings_tab, SettingsTab::Appearance)}),
    );
    if let Some(url) = url {
        post(panel, json!({"event":"script_install","url":url}));
    }
}

fn set_webview_color_scheme(view: &WebviewWindow, dark: bool) {
    if let Err(error) = view.with_webview(move |view| {
        if let Err(error) = unsafe { page_display::set_color_scheme(&view.controller(), dark) } {
            diagnostics::write(format_args!("Unable to set manager color scheme: {error}"));
        }
    }) {
        diagnostics::write(format_args!("Unable to access manager WebView: {error}"));
    }
}

pub(super) unsafe fn change_theme(dark: bool) {
    let open = WINDOWS.with(|windows| {
        windows
            .borrow()
            .iter()
            .map(|(&panel, window)| (panel, window.view.clone()))
            .collect::<Vec<_>>()
    });
    for (panel, view) in open {
        let _ = view.set_theme(chrome::window_theme(dark));
        set_webview_color_scheme(&view, dark);
        post(panel, json!({"event":"theme_changed","dark":dark}));
    }
}

fn corner_event(prefs: &preferences::Preferences) -> Value {
    json!({"event":"corners_changed","rounded":prefs.rounded,"radius":prefs.radius})
}

pub(super) fn refresh_corners(prefs: &preferences::Preferences) {
    let open = WINDOWS.with(|windows| windows.borrow().keys().copied().collect::<Vec<_>>());
    for panel in open {
        post(panel, corner_event(prefs));
    }
}

pub(super) unsafe fn ad_toggled(enabled: bool) {
    post(
        Panel::Settings,
        json!({"event":"ad_toggled","enabled":enabled}),
    );
}

pub(super) unsafe fn proxy_toggled(enabled: bool, pending: bool) {
    post(
        Panel::Settings,
        json!({"event":"proxy_toggled","enabled":enabled,"pending":pending}),
    );
}

pub(super) unsafe fn opacity_changed(value: u8) {
    post(
        Panel::Settings,
        json!({"event":"opacity_changed","value":value}),
    );
}

fn capture_lost(owner: usize, generation: u64) {
    let _ = unsafe {
        PostMessageW(
            Some(HWND(owner as *mut _)),
            CAPTURE_LOST,
            WPARAM(generation as usize),
            LPARAM(0),
        )
    };
}

pub(super) fn hotkey_capture_ended(generation: u64, token: u64) {
    for panel in [Panel::Settings, Panel::Groups] {
        if current(panel, generation) {
            post(panel, json!({"event":"hotkey_capture_ended","token":token}));
            break;
        }
    }
}

fn hotkeys(app: &App) -> Value {
    let prefs = &app.preferences;
    let key_label = |key: Option<Hotkey>| {
        key.filter(|key| {
            app.active_hotkey_capture.is_some() || !app.unregistered_hotkeys.contains(&Some(*key))
        })
        .map(Hotkey::label)
        .unwrap_or_else(|| "未绑定".into())
    };
    json!({
        "enabled": prefs.boss_enabled, "boss":prefs.boss_hotkey, "lock":prefs.lock_hotkey,
        "pause": prefs.pause_on_boss, "actualBoss":key_label(app.boss_key),
        "actualLock":key_label(app.lock_key), "bossOverride":app.boss_override.is_some(),
        "lockOverride":app.lock_override.is_some()
    })
}

pub(super) unsafe fn hotkeys_changed(app: &App) {
    post(
        Panel::Settings,
        json!({"event":"hotkeys_changed","settings":hotkeys(app)}),
    );
}

unsafe fn dispatch(panel: Panel, generation: u64, window: usize, root: PathBuf, request: Request) {
    let Request { id, op, args } = request;
    if (panel == Panel::Settings && op == "pick_icon")
        || (panel == Panel::Groups
            && matches!(
                op.as_str(),
                "pick_icon" | "read_group_file" | "save_group_file"
            ))
    {
        let hwnd = HWND(window as *mut _);
        FILE_REQUESTS.with(|queue| {
            queue.borrow_mut().push(FileRequest {
                panel,
                generation,
                hwnd,
                id,
                op,
            })
        });
        let _ = PostMessageW(Some(hwnd), FILE_DIALOG, WPARAM(0), LPARAM(0));
        return;
    }
    if (panel == Panel::Settings && op == "settings_save")
        || (panel == Panel::Groups
            && matches!(op.as_str(), "save" | "apply_instance" | "launch_new"))
    {
        mutate(|app| app.end_hotkey_capture(None, None));
    }
    let finish_group = panel == Panel::Groups && op == "launch";
    let refresh_scripts =
        panel == Panel::Settings && matches!(op.as_str(), "save" | "toggle" | "delete");
    let local = match (panel, op.as_str()) {
        (_, "ready") => {
            if matches!(panel, Panel::Settings | Panel::Groups) {
                mutate(|app| app.end_hotkey_capture(Some(generation), None));
            }
            let (view, bookmark) = WINDOWS.with(|windows| {
                let mut windows = windows.borrow_mut();
                let window = windows.get_mut(&panel).expect("current manager window");
                window.ready = true;
                window.latest_capture = 0;
                (window.view.clone(), window.bookmark_edit.take())
            });
            if let Some(event) = APP.with(|app| {
                app.borrow()
                    .as_ref()
                    .map(|app| corner_event(&app.preferences))
            }) {
                post(panel, event);
            }
            let _ = view.show();
            let _ = view.set_focus();
            if panel == Panel::Settings {
                show_settings_tab(panel);
            }
            if let Some(id) = bookmark {
                post(panel, json!({"event":"bookmark_edit", "id":id}));
            }
            Some(Ok(Value::Null))
        }
        (Panel::Settings | Panel::Groups, "hotkey_capture") => Some(update_hotkey_capture(
            panel,
            generation,
            HWND(window as *mut _),
            &args,
        )),
        (Panel::Settings, "settings_save") => Some(save_settings(&args)),
        (Panel::Settings, "privacy_get") => {
            WINDOWS.with(|windows| {
                if let Some(window) = windows.borrow_mut().get_mut(&panel) {
                    window.settings_tab = SettingsTab::Privacy;
                }
            });
            Some(read_privacy())
        }
        (Panel::Settings, "privacy_erase_path") => {
            Some(privacy_wipe::validate(&root).map(|path| json!(path)))
        }
        (
            Panel::Settings,
            "privacy_enable" | "privacy_change" | "privacy_disable" | "privacy_timeout"
            | "privacy_erase",
        ) => Some(save_privacy(&root, &op, &args)),
        (
            Panel::Settings,
            "settings_get" | "window_get" | "hotkeys_get" | "appearance_get" | "browser_get"
            | "ad_get",
        ) => Some(read_settings(&op)),
        (Panel::Settings, "ad_defaults") => {
            Some(Ok(json!(adblock::Config::default().rules.join("\n"))))
        }
        (Panel::Settings, "about") => Some(Ok(json!({"version":env!("CARGO_PKG_VERSION")}))),
        (Panel::Settings, "download_update") => Some(
            args["version"]
                .as_str()
                .and_then(release::asset_url)
                .ok_or_else(|| invalid("Rust 发行版本无效"))
                .and_then(|url| {
                    super::window_settings::open_external(HWND(window as *mut _), &url)
                        .map_err(io::Error::other)
                })
                .map(|_| Value::Null),
        ),
        (Panel::Settings, "project_page" | "release_page") => {
            let address = if op == "project_page" {
                "https://github.com/xiaoyanu/tray-chrome"
            } else {
                "https://github.com/xiaoyanu/tray-chrome/releases"
            };
            Some(
                super::window_settings::open_external(HWND(window as *mut _), address)
                    .map(|_| Value::Null)
                    .map_err(io::Error::other),
            )
        }
        (Panel::Settings, "close_settings") => {
            let _ = PostMessageW(Some(HWND(window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            Some(Ok(Value::Null))
        }
        (Panel::Settings, "proxy_restart") => {
            let hwnd = APP.with(|state| state.borrow().as_ref().map(|app| app.hwnd));
            Some(
                hwnd.ok_or_else(|| invalid("浏览器尚未就绪"))
                    .and_then(|hwnd| {
                        PostMessageW(Some(hwnd), ACTION, WPARAM(PROXY_RESTART), LPARAM(0))
                            .map_err(io::Error::other)?;
                        Ok(Value::Null)
                    }),
            )
        }
        (Panel::Bookmarks | Panel::History, "open_url") => {
            let result = args["url"]
                .as_str()
                .filter(|url| data::is_http_url(url))
                .map_or_else(
                    || Err(invalid("仅支持 HTTP / HTTPS 网址")),
                    |url| {
                        mutate(|app| app.open_library_url(url.to_owned()));
                        Ok(Value::Null)
                    },
                );
            Some(result)
        }
        (Panel::Settings, "feature") => {
            match args["name"].as_str() {
                Some("groups") => open(Panel::Groups, None),
                Some("bookmarks") => open(Panel::Bookmarks, None),
                _ => {}
            }
            Some(Ok(Value::Null))
        }
        (Panel::Settings, "open_folder") => Some(open_folder(&root.join("userscripts"))),
        (Panel::Groups, "open_folder") => Some(open_folder(&root.join("app-groups"))),
        (Panel::Groups, "reveal_group") => Some(
            group_id(&args)
                .and_then(|id| groups::group_path(&root, id))
                .and_then(|path| reveal_file(&path).map_err(io::Error::other))
                .map(|()| Value::Null),
        ),
        _ => None,
    };
    if let Some(result) = local {
        send_reply(panel, id, result);
        return;
    }
    if finish_group && !library::begin_group_switch() {
        send_reply(panel, id, Err(invalid("正在加载 App 组")));
        return;
    }
    let owner = APP
        .with(|state| state.borrow().as_ref().map(|app| app.hwnd.0 as usize))
        .unwrap_or(0);
    let worker = std::thread::Builder::new()
        .name("library-operation".into())
        .spawn(move || {
            let result = match (panel, op.as_str()) {
                (Panel::Bookmarks, "open_config") => open_bookmark_config(&root),
                (Panel::Bookmarks, _) => bookmarks::handle(&root, &op, &args),
                (Panel::History, _) => history::handle(&root, &op, &args),
                (Panel::Settings, "check_update") => release::check(),
                (Panel::Settings, _) => userscripts::handle(&root, &op, &args),
                (Panel::Groups, "current") => instances::current(&root),
                (Panel::Groups, "export_file") if args["id"].is_null() => instances::capture(&root)
                    .and_then(|entries| {
                        groups::handle(
                            &root,
                            "export_file",
                            &json!({"entries":entries, "path":args["path"]}),
                        )
                    }),
                (
                    Panel::Groups,
                    "show_instance" | "close_instance" | "apply_instance" | "change_instance_icon",
                ) => instances::command(&root, &op, &args),
                (Panel::Groups, "icon_preview") => {
                    groups::icon_preview(&root, args["icon"].as_str())
                }
                (Panel::Groups, "capture") => instances::capture(&root).and_then(|entries| {
                    if args["id"].is_string() {
                        groups::handle(
                            &root,
                            "save",
                            &json!({
                                "id":args["id"], "expected":args["expected"], "entries":entries,
                            }),
                        )
                    } else {
                        groups::handle(
                            &root,
                            "create",
                            &json!({"name":args["name"], "entries":entries}),
                        )
                    }
                }),
                (Panel::Groups, "launch") => group_id(&args)
                    .and_then(|group| groups::launch(&root, group, &std::env::current_exe()?))
                    .map(|_| Value::Null),
                (Panel::Groups, "shortcut") => {
                    group_id(&args).and_then(|id| groups::desktop_shortcut(&root, id))
                }
                (Panel::Groups, "launch_new") => std::env::current_exe()
                    .and_then(|exe| groups::launch_new(&root, args["entry"].clone(), &exe))
                    .map(|_| Value::Null),
                (Panel::Groups, "launch_entry") => group_id(&args)
                    .and_then(|group| {
                        let index = args["index"]
                            .as_u64()
                            .ok_or_else(|| invalid("缺少 App 序号"))?
                            as usize;
                        groups::launch_entry(&root, group, index, &std::env::current_exe()?)
                    })
                    .map(|_| Value::Null),
                (Panel::Groups, _) => groups::handle(&root, &op, &args),
            };
            let queue = REPLIES.get_or_init(|| Mutex::new(Vec::new()));
            if let Ok(mut queue) = queue.lock() {
                queue.push(Reply {
                    panel,
                    generation,
                    id,
                    result,
                    refresh_scripts,
                    finish_group,
                });
            }
            // Send to the browser thread even if the manager closed while a request was running.
            unsafe {
                let target = if owner == 0 { window } else { owner };
                let _ = PostMessageW(
                    Some(HWND(target as *mut _)),
                    MANAGER_REPLY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    if let Err(err) = worker {
        if finish_group {
            library::end_group_switch(false);
        }
        send_reply(panel, id, Err(err));
    }
}

fn read_privacy() -> io::Result<Value> {
    APP.with(|state| {
        state
            .borrow()
            .as_ref()
            .map(|app| app.preferences.privacy.public())
            .ok_or_else(|| invalid("浏览器尚未就绪"))
    })
}

unsafe fn save_privacy(root: &Path, operation: &str, args: &Value) -> io::Result<Value> {
    let updated = privacy::update(root, operation, args)?;
    let public = updated.public();
    mutate(|app| {
        let previous = std::mem::replace(&mut app.preferences.privacy, updated);
        app.apply_privacy_settings(previous, true);
    });
    Ok(public)
}

pub(super) fn privacy_changed(settings: &privacy::Settings) {
    post(
        Panel::Settings,
        json!({"event":"privacy_changed", "settings":settings.public()}),
    );
}

fn read_settings(op: &str) -> io::Result<Value> {
    APP.with(|state| {
        let state = state.borrow();
        let app = state.as_ref().ok_or_else(|| invalid("浏览器尚未就绪"))?;
        let snapshot = settings_snapshot(app);
        Ok(op
            .strip_suffix("_get")
            .filter(|key| *key != "settings")
            .map_or_else(
                || snapshot.clone(),
                |key| snapshot[if key == "ad" { "ads" } else { key }].clone(),
            ))
    })
}

fn settings_snapshot(app: &App) -> Value {
    let prefs = &app.preferences;
    let [left, top, right, bottom] = app.normal_bounds.unwrap_or([0, 0, 360, 640]);
    let dpi = unsafe { GetDpiForWindow(app.hwnd).max(96) } as i32;
    let current_icon = app
        .icon_path
        .as_deref()
        .and_then(Path::to_str)
        .unwrap_or(&prefs.icon);
    let icon_choice = preferences::ICONS
        .iter()
        .find(|(_, path)| *path == current_icon)
        .map_or("custom", |(id, _)| id);
    json!({
        "window": {
            "width": (right-left)*96/dpi, "height": (bottom-top)*96/dpi,
            "pinned":app.pinned, "clean":app.clean, "animation":prefs.animation,
        },
        "appearance": {
            "dark":prefs.dark_theme, "addressAtTop":prefs.address_at_top, "toolbar":prefs.bottom_toolbar, "defaults":preferences::default_toolbar(),
            "rounded":prefs.rounded, "radius":prefs.radius, "pageRounded":prefs.page_rounded,
            "opacity":app.opacity, "icon":icon_choice,
            "customIcon": if icon_choice == "custom" { current_icon } else { "" },
        },
        "hotkeys": hotkeys(app),
        "browser": {
            "mobile":prefs.mobile, "zoom":preferences::zoom_text(prefs.default_zoom),
            "currentZoom":preferences::zoom_text(app.page_zoom()), "currentSite":app.current_zoom_site(),
            "home":prefs.home, "searchEngine":prefs.search_engine,
            "enabled":prefs.proxy.enabled, "address":prefs.proxy.address, "pending":app.proxy_pending(),
        },
        "ads": {
            "enabled":prefs.adblock.enabled, "rules":prefs.adblock.rules.join("\n"),
            "allow":prefs.adblock.allow.join("\n"),
        },
    })
}

fn update_settings_fields(prefs: &mut preferences::Preferences, args: &Value) -> io::Result<()> {
    let browser = &args["browser"];
    if let Some(mobile) = browser["mobile"].as_bool() {
        prefs.mobile = mobile;
    }
    if let Some(zoom) = browser["zoom"].as_str() {
        prefs.default_zoom = preferences::parse_zoom(zoom)
            .ok_or_else(|| invalid("请输入 30–300 之间的缩放百分比"))?;
    }
    if let Some(zoom) = browser["currentZoom"].as_str() {
        let site = browser["currentSite"]
            .as_str()
            .filter(|host| preferences::site(&format!("http://{host}/")).as_deref() == Some(*host))
            .ok_or_else(|| invalid("当前页面没有可保存缩放的网站"))?;
        let zoom = preferences::parse_zoom(zoom)
            .ok_or_else(|| invalid("网站缩放请输入 30–300 之间的百分比"))?;
        prefs.site_zooms.insert(site.into(), zoom);
    }
    if let Some(home) = browser["home"].as_str() {
        prefs.home = preferences::homepage(home)?;
    }
    if let Some(engine) = browser.get("searchEngine") {
        prefs.search_engine =
            serde_json::from_value(engine.clone()).map_err(|_| invalid("请选择有效的搜索引擎"))?;
    }
    if browser.get("enabled").is_some() || browser.get("address").is_some() {
        let enabled = browser["enabled"].as_bool().unwrap_or(prefs.proxy.enabled);
        let address = browser["address"].as_str().unwrap_or(&prefs.proxy.address);
        prefs.proxy = preferences::Proxy::parse(enabled, address)?;
    }
    let ads = &args["ads"];
    if let Some(enabled) = ads["enabled"].as_bool() {
        prefs.adblock.enabled = enabled;
    }
    for (key, target) in [
        ("rules", &mut prefs.adblock.rules),
        ("allow", &mut prefs.adblock.allow),
    ] {
        if let Some(text) = ads[key].as_str() {
            *target = text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
        }
    }
    if let Some(animation) = args["window"]["animation"].as_bool() {
        prefs.animation = animation;
    }
    let appearance = &args["appearance"];
    if let Some(dark) = appearance["dark"].as_bool() {
        prefs.dark_theme = dark;
    }
    if let Some(top) = appearance["addressAtTop"].as_bool() {
        prefs.address_at_top = top;
    }
    if let Some(selected) = appearance["toolbar"].as_array() {
        prefs.bottom_toolbar = preferences::QUICK_ACTIONS
            .iter()
            .filter(|name| selected.iter().any(|item| item.as_str() == Some(**name)))
            .map(|name| (*name).to_owned())
            .collect();
    }
    if let Some(rounded) = appearance["rounded"].as_bool() {
        prefs.rounded = rounded;
    }
    if let Some(rounded) = appearance["pageRounded"].as_bool() {
        prefs.page_rounded = rounded;
    }
    if let Some(radius) = appearance.get("radius") {
        prefs.radius = radius
            .as_u64()
            .filter(|value| *value <= 200)
            .ok_or_else(|| invalid("圆角半径请输入 0–200 之间的整数"))?
            as u8;
    }
    Ok(())
}

fn prepare_icon(app: &App, args: &Value) -> io::Result<Option<(PathBuf, HICON, bool)>> {
    let current_icon = app.icon_path.as_deref();
    let (path, imported) = match args["icon"].as_str() {
        None => return Ok(None),
        Some("custom") => {
            let path = args["customIcon"]
                .as_str()
                .filter(|path| !path.is_empty())
                .ok_or_else(|| invalid("请选择 PNG / ICO 图标文件"))?;
            if let Some(crop) = args["croppedIcon"].as_str() {
                (
                    super::window_settings::cropped_icon(&app.data_root, crop)?,
                    true,
                )
            } else if Some(Path::new(path)) == current_icon {
                return Ok(None);
            } else if path == app.preferences.icon {
                (groups::local_icon(&app.data_root, Path::new(path)), false)
            } else {
                (
                    super::window_settings::save_icon_file(&app.data_root, Path::new(path))?,
                    true,
                )
            }
        }
        Some(name) => {
            let path = preferences::ICONS
                .iter()
                .find(|(id, _)| *id == name)
                .ok_or_else(|| invalid("请选择图标"))?
                .1;
            if Some(Path::new(path)) == current_icon {
                return Ok(None);
            }
            (PathBuf::from(path), false)
        }
    };
    match groups::load_icon(&path) {
        Ok(icon) => Ok(Some((path, icon, imported))),
        Err(error) => {
            if imported {
                let _ = std::fs::remove_file(path);
            }
            Err(error)
        }
    }
}

unsafe fn update_hotkey_capture(
    panel: Panel,
    generation: u64,
    hwnd: HWND,
    args: &Value,
) -> io::Result<Value> {
    let active = args["active"]
        .as_bool()
        .ok_or_else(|| invalid("缺少录制状态"))?;
    let token = args["token"]
        .as_u64()
        .ok_or_else(|| invalid("缺少录制编号"))?;
    if active && GetForegroundWindow() != hwnd {
        return Err(invalid("请在当前窗口录制快捷键"));
    }
    let renew = args["renew"].as_bool().unwrap_or(false);
    let accepted = WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let Some(window) = windows
            .get_mut(&panel)
            .filter(|window| window.generation == generation)
        else {
            return false;
        };
        if active && !renew && token <= window.latest_capture {
            return false;
        }
        window.latest_capture = window.latest_capture.max(token);
        true
    });
    if !accepted {
        return Err(invalid("快捷键录制已结束，请重新开始"));
    }
    let mut result = Err(invalid("浏览器尚未就绪"));
    mutate(|app| {
        result = if active {
            app.start_hotkey_capture(generation, token, renew)
        } else {
            app.end_hotkey_capture(Some(generation), Some(token));
            Ok(())
        };
    });
    result.map(|()| Value::Null)
}

fn save_settings(args: &Value) -> io::Result<Value> {
    let mut result = Err(invalid("浏览器尚未就绪"));
    mutate(|app| unsafe {
        result = apply_settings(app, args).map(|()| settings_snapshot(app));
    });
    result
}

unsafe fn apply_settings(app: &mut App, args: &Value) -> io::Result<()> {
    let appearance = &args["appearance"];
    let opacity = appearance["opacity"]
        .as_u64()
        .filter(|value| *value <= 100)
        .map(|value| value as u8);
    let replacement = prepare_icon(app, appearance)?;
    if let Err(error) = app.save_settings(args.get("window"), args.get("hotkeys"), |prefs| {
        update_settings_fields(prefs, args)?;
        if let Some((path, _, _)) = &replacement {
            prefs.icon = path.to_string_lossy().into_owned();
        }
        if let Some(value) = opacity.filter(|value| *value > 0) {
            prefs.opacity = Some(value);
        }
        Ok(())
    }) {
        if let Some((path, icon, imported)) = replacement {
            let _ = DestroyIcon(icon);
            if imported {
                let _ = std::fs::remove_file(path);
            }
        }
        return Err(error);
    }
    if let Some((path, icon, _)) = replacement {
        app.replace_icon(path, icon);
        app.icon_override = false;
    }
    if opacity == Some(0) {
        app.hide_immediately();
    } else if let Some(opacity) = opacity {
        app.cancel_opacity_preview();
        if app.opacity != opacity || app.opacity_override.is_some() {
            app.apply_saved_opacity(opacity);
        }
        app.layout();
    }
    Ok(())
}

fn open_folder(path: &Path) -> io::Result<Value> {
    std::fs::create_dir_all(path)?;
    let exe = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("无法打开资源管理器"))?
        .join("explorer.exe");
    std::process::Command::new(exe)
        .arg(path)
        .spawn()
        .map(|_| Value::Null)
}

fn open_bookmark_config(root: &Path) -> io::Result<Value> {
    let config = bookmarks::config_path(root)?;
    let editor = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .ok_or_else(|| invalid("无法打开记事本"))?
        .join("System32/notepad.exe");
    std::process::Command::new(editor)
        .arg(config)
        .spawn()
        .map(|_| Value::Null)
}

unsafe fn reveal_file(path: &Path) -> Result<()> {
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;

    let mut item: *mut ITEMIDLIST = std::ptr::null_mut();
    let path = HSTRING::from(path.as_os_str());
    SHParseDisplayName(&path, None, &mut item, 0, None)?;
    // With no child list, Explorer opens the parent and selects this item.
    let result = SHOpenFolderAndSelectItems(item, None, 0);
    CoTaskMemFree(Some(item.cast()));
    result
}

unsafe fn open_file_dialog(hwnd: HWND) {
    let request = FILE_REQUESTS.with(|queue| {
        let mut queue = queue.borrow_mut();
        let index = queue.iter().position(|request| request.hwnd == hwnd)?;
        Some(queue.remove(index))
    });
    let Some(request) = request else {
        return;
    };
    if privacy::locked() || !current(request.panel, request.generation) {
        return;
    }
    let icon = request.op == "pick_icon";
    let save = request.op == "save_group_file";
    let result = choose_file(hwnd, icon, save)
        .map_err(io::Error::other)
        .and_then(|path| {
            let Some(path) = path else {
                return Ok(Value::Null);
            };
            if save {
                return Ok(json!(path));
            }
            if request.panel == Panel::Settings
                && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
                use std::io::Read;
                let mut file = std::fs::File::open(&path)?.take(5 * 1024 * 1024 + 1);
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                if bytes.len() > 5 * 1024 * 1024 {
                    return Err(invalid("请选择小于 5 MiB 的 PNG 图标"));
                }
                let handle = groups::png_icon(&bytes)?;
                let _ = DestroyIcon(handle);
                return Ok(json!({"path":path, "image":format!("data:image/png;base64,{}", userscripts::base64(&bytes))}));
            }
            if icon {
                if request.panel == Panel::Groups {
                    return super::window_settings::save_icon_file(&path_root()?, &path)
                        .map(|stored| json!(stored));
                }
                return Ok(json!(path));
            }
            use std::io::Read;
            let mut file = std::fs::File::open(&path)?.take(15 * 1024 * 1024 + 1);
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            if bytes.len() > 15 * 1024 * 1024 {
                return Err(invalid("请选择小于 15 MB 的组文件"));
            }
            let document: Value =
                serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
            Ok(json!({"document":document, "source_dir":path.parent()}))
        });
    if current(request.panel, request.generation) {
        send_reply(request.panel, request.id, result);
    }
}

fn path_root() -> io::Result<PathBuf> {
    APP.with(|state| {
        state
            .borrow()
            .as_ref()
            .map(|app| app.data_root.clone())
            .ok_or_else(|| invalid("浏览器尚未就绪"))
    })
}

unsafe fn choose_file(hwnd: HWND, icon: bool, save: bool) -> Result<Option<PathBuf>> {
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    let dialog: IFileDialog = if save {
        let save: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        save.SetTitle(w!("另存 App 组"))?;
        save.SetFileName(w!("apps.json"))?;
        save.SetDefaultExtension(w!("json"))?;
        save.cast()?
    } else {
        let open: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        open.cast()?
    };
    let file_option = if save {
        FOS_OVERWRITEPROMPT
    } else {
        FOS_FILEMUSTEXIST
    };
    dialog.SetOptions(file_option | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM)?;
    let filter = if icon {
        COMDLG_FILTERSPEC {
            pszName: w!("图标 (PNG / ICO)"),
            pszSpec: w!("*.png;*.ico"),
        }
    } else {
        COMDLG_FILTERSPEC {
            pszName: w!("App 组 JSON"),
            pszSpec: w!("*.json"),
        }
    };
    dialog.SetFileTypes(&[filter])?;
    if let Err(error) = dialog.Show(Some(hwnd)) {
        if error.code().0 == 0x800704c7_u32 as i32 {
            return Ok(None);
        }
        return Err(error);
    }
    let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
    Ok(Some(PathBuf::from(CoTaskMemPWSTR::from(path).to_string())))
}

fn group_id(args: &Value) -> io::Result<&str> {
    args["id"]
        .as_str()
        .ok_or_else(|| invalid("请选择一个 App 组"))
}

pub(super) fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

unsafe fn send_reply(panel: Panel, id: u32, result: io::Result<Value>) {
    post(
        panel,
        match result {
            Ok(data) => json!({"id":id,"data":data}),
            Err(err) => {
                let field = err
                    .get_ref()
                    .and_then(|source| source.downcast_ref::<window_settings::HotkeyError>())
                    .map(|source| source.field);
                json!({"id":id,"error":err.to_string(),"field":field})
            }
        },
    );
}

pub(super) unsafe fn dispatch_replies() {
    let Some(queue) = REPLIES.get() else { return };
    let Ok(mut queue) = queue.lock() else { return };
    let replies = std::mem::take(&mut *queue);
    drop(queue);
    for reply in replies {
        let success = reply.result.is_ok();
        if reply.refresh_scripts && success {
            mutate(|app| app.refresh_user_scripts());
        }
        if reply.generation == 0 {
            if let Err(error) = reply.result {
                let hwnd = APP
                    .with(|state| state.borrow().as_ref().map(|app| app.hwnd))
                    .unwrap_or_default();
                show_error(hwnd, &Error::new(E_FAIL, error.to_string()));
            }
        } else if current(reply.panel, reply.generation) {
            send_reply(reply.panel, reply.id, reply.result);
        }
        if reply.finish_group {
            library::end_group_switch(success);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == FILE_DIALOG {
        open_file_dialog(hwnd);
        return LRESULT(0);
    }
    let result = DefSubclassProc(hwnd, msg, wp, lp);
    if msg == WM_STYLECHANGING && wp.0 as i32 == GWL_EXSTYLE.0 {
        // Tao omits the taskbar style on owned windows.
        (*(lp.0 as *mut STYLESTRUCT)).styleNew |= WS_EX_APPWINDOW.0;
    }
    result
}

pub(super) unsafe fn close_all() {
    let open = WINDOWS.with(|windows| {
        windows
            .borrow()
            .values()
            .map(|window| window.view.clone())
            .collect::<Vec<_>>()
    });
    for window in open {
        let _ = window.destroy();
    }
}

pub(super) unsafe fn launch_from_tray(hwnd: HWND, root: PathBuf, id: String) {
    if privacy::locked() || !library::begin_group_switch() {
        return;
    }
    let owner = hwnd.0 as usize;
    if let Err(error) = std::thread::Builder::new()
        .name("app-group-launch".into())
        .spawn(move || {
            let result = std::env::current_exe()
                .and_then(|exe| groups::launch(&root, &id, &exe))
                .map(|_| Value::Null);
            if let Ok(mut queue) = REPLIES.get_or_init(|| Mutex::new(Vec::new())).lock() {
                queue.push(Reply {
                    panel: Panel::Groups,
                    generation: 0,
                    id: 0,
                    result,
                    refresh_scripts: false,
                    finish_group: true,
                });
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(owner as *mut _)),
                    MANAGER_REPLY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        })
    {
        library::end_group_switch(false);
        show_error(hwnd, &Error::new(E_FAIL, error.to_string()));
    }
}
