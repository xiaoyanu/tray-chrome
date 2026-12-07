use super::*;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::{Mutex, OnceLock},
};
use webview2_com::{
    CoTaskMemPWSTR, CreateCoreWebView2ControllerCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2Controller, ICoreWebView2_2,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    },
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler,
};
use windows::core::{Interface, PWSTR};
const UI_URL: &str = "https://library.traychrome.invalid/";

const FILE_DIALOG: u32 = WM_APP + 41;
const CLASS: PCWSTR = w!("TrayChromeRustManager");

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

    fn title(self) -> PCWSTR {
        match self {
            Self::Bookmarks => w!("书签管理器"),
            Self::History => w!("历史记录"),
            Self::Settings => w!("设置"),
            Self::Groups => w!("App 组管理"),
        }
    }
}

struct Window {
    hwnd: HWND,
    generation: u64,
    controller: Option<ICoreWebView2Controller>,
    install: Option<String>,
    bookmark_edit: Option<String>,
    settings_tab: SettingsTab,
    ready: bool,
    bookmark_stamp: Option<(std::time::SystemTime, u64)>,
}

#[derive(Clone, Copy)]
enum SettingsTab {
    Window,
    Appearance,
    Scripts,
    Browser,
    Ads,
}

impl SettingsTab {
    fn id(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Appearance => "appearance",
            Self::Scripts => "scripts",
            Self::Browser => "browser",
            Self::Ads => "ads",
        }
    }
}

thread_local! {
    static WINDOWS: RefCell<HashMap<Panel, Window>> = RefCell::default();
    static FILE_REQUESTS: RefCell<Vec<FileRequest>> = const { RefCell::new(Vec::new()) };
    static NEXT_WINDOW: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Deserialize)]
struct Request {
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
    let Some((root, instance, environment)) = APP.with(|state| {
        let state = state.borrow();
        let app = state.as_ref()?;
        Some((
            app.data_root.clone(),
            app.instance,
            app.environment.clone()?,
        ))
    }) else {
        return;
    };
    let result = unsafe { create(panel, instance, &environment, root, install, settings_tab) };
    if let Err(err) = result {
        show_error(HWND::default(), &err);
    }
}

unsafe fn create(
    panel: Panel,
    instance: HINSTANCE,
    environment: &ICoreWebView2Environment,
    root: PathBuf,
    install: Option<String>,
    settings_tab: SettingsTab,
) -> Result<()> {
    let atom = RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: instance,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hbrBackground: HBRUSH((COLOR_BTNFACE.0 as usize + 1) as *mut _),
        lpszClassName: CLASS,
        ..Default::default()
    });
    if atom == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
        return Err(Error::from_thread());
    }
    let hwnd = CreateWindowExW(
        WS_EX_APPWINDOW,
        CLASS,
        panel.title(),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        950,
        670,
        None,
        None,
        Some(instance),
        None,
    )?;
    let generation = NEXT_WINDOW.with(|value| {
        let next = value.get() + 1;
        value.set(next);
        next
    });
    WINDOWS.with(|windows| {
        windows.borrow_mut().insert(
            panel,
            Window {
                hwnd,
                generation,
                controller: None,
                install,
                bookmark_edit: None,
                settings_tab,
                ready: false,
                bookmark_stamp: (panel == Panel::Bookmarks)
                    .then(|| bookmark_stamp(&root))
                    .flatten(),
            },
        );
    });
    let _ = ShowWindow(hwnd, SW_SHOW);
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |result, controller| unsafe {
            if !current(panel, generation) {
                if let Some(controller) = controller {
                    let _ = controller.Close();
                }
                return Ok(());
            }
            let result = result
                .and_then(|_| controller.ok_or_else(|| Error::from(E_POINTER)))
                .and_then(|controller| initialize(panel, hwnd, generation, &root, controller));
            if let Err(err) = result {
                show_error(hwnd, &err);
                let _ = DestroyWindow(hwnd);
            }
            Ok(())
        },
    ));
    if let Err(err) = environment.CreateCoreWebView2Controller(hwnd, &handler) {
        let _ = DestroyWindow(hwnd);
        return Err(err);
    }
    Ok(())
}

unsafe fn initialize(
    panel: Panel,
    hwnd: HWND,
    generation: u64,
    root: &Path,
    controller: ICoreWebView2Controller,
) -> Result<()> {
    let view = controller.CoreWebView2()?;
    let dark = APP.with(|state| {
        state
            .borrow()
            .as_ref()
            .is_some_and(|app| app.preferences.dark_theme)
    });
    page_display::apply_theme(&controller, dark)?;
    let settings = view.Settings()?;
    settings.SetAreHostObjectsAllowed(false)?;
    settings.SetAreDefaultContextMenusEnabled(false)?;
    settings.SetAreDevToolsEnabled(false)?;
    let html = include_str!("manager.html").replace("__TRAYCHROME_PANEL__", panel.page());
    let environment = view.cast::<ICoreWebView2_2>()?.Environment()?;
    view.AddWebResourceRequestedFilter(
        w!("https://library.traychrome.invalid/*"),
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    )?;
    view.add_WebResourceRequested(
        &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let exact = CoTaskMemPWSTR::from(uri).to_string() == UI_URL;
                let content = if exact { html.as_bytes() } else { &[] };
                let stream =
                    SHCreateMemStream(Some(content)).ok_or_else(|| Error::from(E_OUTOFMEMORY))?;
                let response = environment.CreateWebResourceResponse(
                    &stream,
                    if exact { 200 } else { 404 },
                    if exact { w!("OK") } else { w!("Not Found") },
                    w!("Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store"),
                )?;
                args.SetResponse(&response)?;
            }
            Ok(())
        })),
        &mut 0,
    )?;
    view.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(|_, args| {
            if let Some(args) = args {
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                if CoTaskMemPWSTR::from(uri).to_string() != UI_URL {
                    args.SetCancel(true)?;
                }
            }
            Ok(())
        })),
        &mut 0,
    )?;
    view.add_NewWindowRequested(
        &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
            if let Some(args) = args {
                args.SetHandled(true)?;
            }
            Ok(())
        })),
        &mut 0,
    )?;
    let root = root.to_owned();
    let address = hwnd.0 as usize;
    view.add_WebMessageReceived(
        &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut origin = PWSTR::null();
                args.Source(&mut origin)?;
                if CoTaskMemPWSTR::from(origin).to_string() != UI_URL || !current(panel, generation)
                {
                    return Ok(());
                }
                let mut message = PWSTR::null();
                args.WebMessageAsJson(&mut message)?;
                let message = CoTaskMemPWSTR::from(message).to_string();
                if message.len() <= 32 * 1024 * 1024 {
                    if let Ok(request) = serde_json::from_str(&message) {
                        dispatch(panel, generation, address, root.clone(), request);
                    }
                }
            }
            Ok(())
        })),
        &mut 0,
    )?;
    WINDOWS.with(|windows| {
        if let Some(window) = windows.borrow_mut().get_mut(&panel) {
            window.controller = Some(controller.clone());
        }
    });
    resize(hwnd, &controller);
    controller.SetIsVisible(true)?;
    view.Navigate(&HSTRING::from(UI_URL))?;
    Ok(())
}

fn current(panel: Panel, generation: u64) -> bool {
    WINDOWS.with(|windows| {
        windows
            .borrow()
            .get(&panel)
            .is_some_and(|window| window.generation == generation)
    })
}

unsafe fn try_view(panel: Panel) -> Option<ICoreWebView2> {
    WINDOWS.with(|windows| {
        let windows = windows.borrow();
        windows
            .get(&panel)?
            .controller
            .as_ref()?
            .CoreWebView2()
            .ok()
    })
}

unsafe fn post(panel: Panel, json: Value) {
    if let Some(view) = try_view(panel) {
        let _ = view.PostWebMessageAsJson(&HSTRING::from(json.to_string()));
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

pub(super) unsafe fn change_theme(dark: bool) {
    WINDOWS.with(|windows| {
        for controller in windows
            .borrow()
            .values()
            .filter_map(|window| window.controller.as_ref())
        {
            let _ = page_display::apply_theme(controller, dark);
        }
    });
    post(
        Panel::Settings,
        json!({"event":"theme_changed","dark":dark}),
    );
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

fn hotkeys(app: &App) -> Value {
    let prefs = &app.preferences;
    let key_label = |key: Option<Hotkey>| key.map(Hotkey::label).unwrap_or_else(|| "未绑定".into());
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
    let finish_group = panel == Panel::Groups && op == "launch";
    let refresh_scripts =
        panel == Panel::Settings && matches!(op.as_str(), "save" | "toggle" | "delete");
    let local = match (panel, op.as_str()) {
        (_, "ready") => {
            let bookmark = WINDOWS.with(|windows| {
                let mut windows = windows.borrow_mut();
                let window = windows.get_mut(&panel)?;
                window.ready = true;
                window.bookmark_edit.take()
            });
            if panel == Panel::Settings {
                show_settings_tab(panel);
            }
            if let Some(id) = bookmark {
                post(panel, json!({"event":"bookmark_edit", "id":id}));
            }
            Some(Ok(Value::Null))
        }
        (Panel::Settings, "settings_save") => Some(save_settings(&args)),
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
                (Panel::Groups, "icon_preview") => groups::icon_preview(args["icon"].as_str()),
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
            "dark":prefs.dark_theme, "toolbar":prefs.bottom_toolbar, "defaults":preferences::default_toolbar(),
            "rounded":prefs.rounded, "radius":prefs.radius, "opacity":app.opacity, "icon":icon_choice,
            "customIcon": if icon_choice == "custom" { current_icon } else { "" },
        },
        "hotkeys": hotkeys(app),
        "browser": {
            "mobile":prefs.mobile, "zoom":preferences::zoom_text(prefs.default_zoom),
            "currentZoom":preferences::zoom_text(app.page_zoom()), "currentSite":app.current_zoom_site(),
            "home":prefs.home,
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
    if let Some(selected) = appearance["toolbar"].as_array() {
        prefs.bottom_toolbar = preferences::TOOLBAR_ITEMS
            .iter()
            .filter(|(name, _)| selected.iter().any(|item| item.as_str() == Some(name)))
            .map(|(name, _)| (*name).to_owned())
            .collect();
    }
    if let Some(rounded) = appearance["rounded"].as_bool() {
        prefs.rounded = rounded;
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
                (PathBuf::from(path), false)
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
    if !current(request.panel, request.generation) {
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
            Err(err) => json!({"id":id,"error":err.to_string()}),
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

unsafe fn resize(hwnd: HWND, controller: &ICoreWebView2Controller) {
    let mut rect = RECT::default();
    if GetClientRect(hwnd, &mut rect).is_ok() {
        let _ = controller.SetBounds(rect);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE | WM_MOVE => WINDOWS.with(|windows| {
            if let Some(controller) = windows
                .borrow()
                .values()
                .find(|window| window.hwnd == hwnd)
                .and_then(|window| window.controller.clone())
            {
                if msg == WM_SIZE {
                    resize(hwnd, &controller);
                } else {
                    let _ = controller.NotifyParentWindowPositionChanged();
                }
            }
        }),
        FILE_DIALOG => open_file_dialog(hwnd),
        WM_ACTIVATE if wp.0 & 0xffff != WA_INACTIVE as usize => {
            let active = WINDOWS.with(|windows| {
                windows
                    .borrow()
                    .get(&Panel::Groups)
                    .is_some_and(|window| window.hwnd == hwnd && window.ready)
            });
            if active {
                post(Panel::Groups, json!({"event":"groups_activated"}));
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
        }
        WM_DESTROY => {
            let removed = WINDOWS.with(|windows| {
                let mut windows = windows.borrow_mut();
                let key = windows
                    .iter()
                    .find(|(_, window)| window.hwnd == hwnd)
                    .map(|(key, _)| *key)?;
                windows.remove(&key)
            });
            if let Some(controller) = removed.and_then(|window| window.controller) {
                let _ = controller.Close();
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

pub(super) unsafe fn close_all() {
    let open = WINDOWS.with(|windows| {
        windows
            .borrow()
            .values()
            .map(|window| window.hwnd)
            .collect::<Vec<_>>()
    });
    for window in open {
        let _ = DestroyWindow(window);
    }
}

pub(super) unsafe fn launch_from_tray(hwnd: HWND, root: PathBuf, id: String) {
    if !library::begin_group_switch() {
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
