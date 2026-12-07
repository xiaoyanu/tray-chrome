#![windows_subsystem = "windows"]

mod adblock;
mod basic_auth;
mod bookmarks;
mod browser;
mod browser_status;
mod data;
mod diagnostics;
mod find;
mod groups;
mod history;
mod instances;
mod library;
mod manager;
mod menu_theme;
mod migration;
mod navigation_history;
mod page_display;
mod preferences;
mod proxy;
mod release;
mod state;
mod ui;
mod userscripts;
mod window_mouse;
mod window_settings;

use browser::Tab;
use manager::Panel;
use serde_json::{json, Value};
use state::{State, Store};
use std::{cell::RefCell, os::windows::ffi::OsStrExt, rc::Rc};
use std::{fs::File, path::PathBuf};
use ui::Toolbar;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use window_settings::OpacityPreview;
use windows::{
    core::{w, Error, Result, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const CLASS: PCWSTR = w!("TrayChromeRustPrototype");
const TITLE: PCWSTR = w!("TrayChrome");
const TBM_GETPOS: u32 = WM_USER;
const TRAY: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;
const ACTION: u32 = WM_APP + 2;
const TAB_DETAILS: u32 = WM_APP + 3;
const TAB_POPUP: u32 = WM_APP + 4;
const MORE_MENU: u32 = WM_APP + 5;
const TAB_MENU: u32 = WM_APP + 6;
const OPEN_PANEL: u32 = WM_APP + 7;
const BOOKMARK_MENU: u32 = WM_APP + 8;
const MANAGER_REPLY: u32 = WM_APP + 9;
const INSTANCE_UPDATE: u32 = WM_APP + 10;
const SCRIPT_INSTALL: u32 = WM_APP + 11;
const SCRIPTS_CHANGED: u32 = WM_APP + 12;
const TAB_MODE_READY: u32 = WM_APP + 13;
const TAB_PAGE_ZOOM: u32 = WM_APP + 14;
const TAB_NATIVE_ZOOM: u32 = WM_APP + 15;
const PROXY_EXITED: u32 = WM_APP + 16;
const QUICK_FOCUS_CHANGED: u32 = WM_APP + 17;
const PAGE_STATUS_CHANGED: u32 = WM_APP + 18;
const TAB_POPUP_READY: u32 = WM_APP + 19;
const TAB_WEB_CLOSE: u32 = WM_APP + 22;
const INSTANCE_SNAPSHOT: u32 = WM_APP + 25;
const LOCK: usize = 1;
const BOSS: usize = 2;
const EXIT: usize = 3;
const OPACITY: usize = 4;
const NEW: usize = 5;
const CLOSE: usize = 6;
const ADDRESS: usize = 7;
const GO: usize = 8;
const BACK: usize = 9;
const FORWARD: usize = 10;
const RELOAD: usize = 11;
const NEXT: usize = 12;
const PREVIOUS: usize = 13;
const TRAY_SHOW: usize = 14;
const REOPEN: usize = 15;
const CLEAN: usize = 16;
const FIND: usize = 17;
const MORE: usize = 18;
const HIDE: usize = 19;
const DRAG: usize = 20;
const PIN: usize = 21;
const SLIDER: usize = 22;
const END_PREVIEW: usize = 23;
const BOOKMARKS: usize = 24;
const HISTORY: usize = 25;
const SETTINGS: usize = 26;
const BOOKMARK_MANAGER: usize = 27;
const GROUP_MANAGER: usize = 28;
const ADD_BOOKMARK: usize = 29;
const SHOW_INSTANCE: usize = 30;
const MOBILE: usize = 31;
const ZOOM: usize = 32;
const ZOOM_DOWN: usize = 33;
const ZOOM_UP: usize = 34;
const ZOOM_RESET: usize = 35;
const ZOOM_INPUT: usize = 36;
const PROXY_TOGGLE: usize = 37;
const PROXY_RESTART: usize = 38;
const SCRIPT_SETTINGS: usize = 39;
const DARK_THEME: usize = 40;
const AD_BLOCK: usize = 41;
const AD_SETTINGS: usize = 42;
const ANIMATION: usize = 43;
const ICON_SETTINGS: usize = 44;
const RESET_WINDOW: usize = 45;
const SHORTCUT: usize = 46;
const ADD_INSTANCE: usize = 47;
const RESTART_INSTANCE: usize = 48;
const OPEN_EXTERNAL: usize = 49;
const PROXY_MENU: usize = 50;
const PROXY_SETTINGS: usize = 51;
const FIND_INPUT: usize = 52;
const FIND_PREVIOUS: usize = 53;
const FIND_NEXT: usize = 54;
const FIND_CLOSE: usize = 55;
const DEVTOOLS: usize = 56;
const TAB_BUTTON: usize = 100;
const MIN_WIDTH: i32 = 280;
const MIN_HEIGHT: i32 = 220;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static SCRIPT_INSTALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static POPUPS: RefCell<Vec<browser::Popup>> = const { RefCell::new(Vec::new()) };
}

struct App {
    hwnd: HWND,
    instance: HINSTANCE,
    toolbar: Toolbar,
    tabs: Vec<Tab>,
    active: usize,
    next_tab: usize,
    environment: Option<ICoreWebView2Environment>,
    preferences: preferences::Preferences,
    preferences_snapshot: Option<Vec<u8>>,
    ad_filter: Rc<RefCell<adblock::Filter>>,
    profile: PathBuf,
    mode_generation: isize,
    zoom_open: bool,
    find: find::Find,
    running_proxy: preferences::Proxy,
    proxy_restart: Option<proxy::Restart>,
    visible: bool,
    locked: bool,
    pinned: bool,
    clean: bool,
    opacity_preview: Option<OpacityPreview>,
    opacity: u8,
    opacity_override: Option<u8>,
    boss_hidden: bool,
    address_focus: bool,
    tray: NOTIFYICONDATAW,
    store: Store,
    saved: State,
    session_lock: Option<File>,
    normal_bounds: Option<[i32; 4]>,
    closed_tabs: Vec<(usize, String)>,
    tab_drag: Option<(usize, i32)>,
    tab_wheel: Option<std::time::Instant>,
    mouse: window_mouse::Mouse,
    data_root: PathBuf,
    boss_key: Option<Hotkey>,
    lock_key: Option<Hotkey>,
    boss_override: Option<Option<Hotkey>>,
    lock_override: Option<Hotkey>,
    pending_hotkeys: [bool; 2],
    group_switch: bool,
    group_ready: Option<PathBuf>,
    startup_tabs: usize,
    icon_path: Option<PathBuf>,
    icon_override: bool,
    custom_icon: Option<HICON>,
    _script_watch: Option<userscripts::Watch>,
}

struct Launch {
    targets: Vec<String>,
    active: usize,
    visible: bool,
    clean: bool,
    position: (i32, i32),
    size: (i32, i32),
    profile: PathBuf,
    preferences: preferences::Preferences,
    startup_opacity: Option<u8>,
    store: Store,
    saved: State,
    session_lock: Option<File>,
    boss_key: Option<Hotkey>,
    lock_key: Option<Hotkey>,
    data_root: PathBuf,
    disable_boss: bool,
    group_ready: Option<PathBuf>,
    icon_path: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Hotkey(HOT_KEY_MODIFIERS, u32);

fn main() {
    let default_panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        diagnostics::write(format_args!("{info}"));
        default_panic_hook(info);
    }));
    match unsafe { run() } {
        Ok(()) => diagnostics::write(format_args!("Exit")),
        Err(error) => unsafe {
            eprintln!("{error}");
            show_error(HWND::default(), &error);
            std::process::exit(1);
        },
    }
}

unsafe fn run() -> Result<()> {
    let mut url = None;
    let mut extra_tabs = Vec::new();
    let mut visibility = None;
    let mut clean = None;
    let mut boss_key = None;
    let mut lock_key = None;
    let mut disable_boss = false;
    let mut group_ready = None;
    let mut launch_group = None;
    let mut app_group = None;
    let mut help = false;
    let mut restart_from = None;
    let mut selected_tab = None;
    let mut startup_opacity = None;
    let mut directory_override = None;
    let mut import_csharp = None;
    let mut import_webview2 = None;
    let mut icon_path = None;
    let mut group_size = None;
    let mut group_position = None;
    let mut position = None;
    let mut size = None;
    let mut args = std::env::args()
        .skip(1)
        .flat_map(|arg| match arg.split_once('=') {
            Some((key @ ("--url" | "--tab" | "--size" | "--app-group"), value)) => {
                vec![key.to_owned(), value.to_owned()]
            }
            _ => vec![arg],
        });
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => url = args.next(),
            "--tab" => {
                if let Some(target) = args.next() {
                    extra_tabs.push(target);
                }
            }
            "--size" => {
                if let Some(pair) = args.next().and_then(|value| parse_pair(&value, 'x')) {
                    size = Some((
                        pair.0.clamp(MIN_WIDTH, 16384),
                        pair.1.clamp(MIN_HEIGHT, 16384),
                    ));
                }
            }
            "--position" => {
                if let Some(pair) = args.next().and_then(|value| parse_pair(&value, ',')) {
                    position = Some(pair);
                }
            }
            "--hidden" => visibility = Some(false),
            "--open" => visibility = Some(true),
            "--clean" => clean = Some(true),
            "--unclean" => clean = Some(false),
            "--no-instance-hotkey" => disable_boss = true,
            "--group-ready" => group_ready = args.next().map(PathBuf::from),
            "--data-directory" => directory_override = args.next().map(PathBuf::from),
            "--import-csharp" | "--import-webview2" => {
                let path = args
                    .next()
                    .filter(|path| !path.is_empty() && !path.starts_with("--"))
                    .ok_or_else(|| Error::new(E_INVALIDARG, format!("{arg} 需要指定目录")))?;
                if arg == "--import-csharp" {
                    import_csharp = Some(PathBuf::from(path));
                } else {
                    import_webview2 = Some(PathBuf::from(path));
                }
            }
            "--launch-app-group" => launch_group = args.next(),
            "--app-group" => {
                app_group = Some(
                    args.next()
                        .filter(|arg| !arg.is_empty() && !arg.starts_with("--"))
                        .ok_or_else(|| {
                            Error::new(E_INVALIDARG, "--app-group 需要指定 JSON 文件路径")
                        })?,
                );
            }
            "--help" | "-h" => help = true,
            "--restart-from" => {
                restart_from = args.next().and_then(|value| value.parse::<u32>().ok())
            }
            "--selected-tab" => {
                selected_tab = args.next().and_then(|value| value.parse::<usize>().ok())
            }
            "--opacity" => {
                startup_opacity = args
                    .next()
                    .and_then(|value| value.parse::<u8>().ok())
                    .filter(|value| (1..=100).contains(value))
            }
            "--icon" => icon_path = args.next().map(PathBuf::from),
            "--group-size" => group_size = args.next().and_then(|value| parse_pair(&value, 'x')),
            "--group-position" => {
                group_position = args.next().and_then(|value| parse_pair(&value, ','))
            }
            "--instance-hotkey" | "--lock-hotkey" => {
                let hotkey = args
                    .next()
                    .as_deref()
                    .and_then(Hotkey::parse)
                    .ok_or_else(|| {
                        Error::new(
                            E_INVALIDARG,
                            format!("无效快捷键：{arg} 需要组合键，例如 Ctrl+Alt+F9"),
                        )
                    })?;
                if arg == "--instance-hotkey" {
                    boss_key = Some(hotkey);
                } else {
                    lock_key = Some(hotkey);
                }
            }
            _ => {}
        }
    }

    if help {
        MessageBoxW(None, w!("--url <网址>、--tab <网址>（可重复）\n--open / --hidden 显示或收起窗口\n--clean / --unclean 启用或关闭极简模式\n--size 宽x高、--position X,Y\n--icon <PNG / ICO 路径>\n--app-group <JSON 文件>\n--import-csharp <旧版目录> --data-directory <新目录>\n--import-webview2 <旧版 WebView2 目录> 可选，随迁移使用\n--instance-hotkey <组合>、--lock-hotkey <组合>"),
            w!("TrayChrome 命令行帮助"), MB_OK | MB_ICONINFORMATION);
        return Ok(());
    }
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let local = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("TEMP"))
        .ok_or_else(|| Error::new(E_FAIL, "No local directory for TrayChrome"))?;
    let directory = PathBuf::from(local).join("TrayChromeRustPrototype");
    let data_root = directory_override
        .or_else(|| std::env::var_os("TRAYCHROME_STATE_DIR").map(PathBuf::from))
        .unwrap_or(directory);
    let data_root =
        std::path::absolute(data_root).map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    if let Some(source) = import_csharp {
        return migration::import(&source, &data_root, import_webview2.as_deref())
            .map_err(|error| Error::new(E_FAIL, format!("迁移旧版数据失败：{error}")));
    }
    if import_webview2.is_some() {
        return Err(Error::new(
            E_INVALIDARG,
            "--import-webview2 需要配合 --import-csharp 使用",
        ));
    }
    diagnostics::start(&data_root);
    if let Some(id) = launch_group {
        return std::env::current_exe()
            .and_then(|exe| groups::launch(&data_root, &id, &exe))
            .map_err(|err| Error::new(E_FAIL, err.to_string()));
    }
    if let Some(path) = app_group {
        return std::env::current_exe()
            .and_then(|exe| groups::launch_file(&data_root, std::path::Path::new(&path), &exe))
            .map_err(|err| Error::new(E_FAIL, err.to_string()));
    }
    let preferences = preferences::Preferences::load(&data_root)
        .map_err(|error| Error::new(E_FAIL, format!("无法读取浏览器设置：{error}")))?;
    if let Some(pid) = restart_from {
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let waited = WaitForSingleObject(process, 10_000);
            let _ = CloseHandle(process);
            if waited != WAIT_OBJECT_0 {
                return Err(Error::new(E_FAIL, "旧实例尚未退出"));
            }
        }
    }
    let store = Store::new(data_root.clone());
    let restore = url.is_none() && extra_tabs.is_empty();
    let visible = visibility.unwrap_or(!restore);
    let session_lock = if restore {
        match store.lock() {
            Ok(file) => Some(file),
            Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) => None,
            Err(error) => {
                return Err(Error::new(
                    E_FAIL,
                    format!("Unable to open session storage: {error}"),
                ))
            }
        }
    } else {
        None
    };
    let saved = store.load();
    let clean = clean.unwrap_or(saved.clean);
    let (targets, active) = if restore && !saved.tabs.is_empty() {
        (saved.tabs.clone(), saved.active)
    } else {
        let mut targets = vec![url.unwrap_or_else(|| preferences.home.clone())];
        targets.extend(extra_tabs);
        let active = selected_tab.unwrap_or_default().min(targets.len() - 1);
        (targets, active)
    };
    let saved_rect = if group_ready.is_some() {
        None
    } else {
        saved.bounds.and_then(on_screen_bounds)
    };
    let position = position.or_else(|| saved_rect.map(|rect| (rect.left, rect.top)));
    let (work, dpi) = startup_screen(position.or(group_position));
    let size = size
        .or_else(|| {
            group_size.map(|(width, height)| {
                (
                    width.clamp(MIN_WIDTH, 3840) * dpi / 96,
                    height.clamp(MIN_HEIGHT, 3840) * dpi / 96,
                )
            })
        })
        .or_else(|| saved_rect.map(|rect| (rect.right - rect.left, rect.bottom - rect.top)))
        .unwrap_or((360 * dpi / 96, 640 * dpi / 96));
    let position = position.or_else(|| {
        let (left, top) = group_position?;
        let left = left.saturating_mul(dpi) / 96;
        let top = top.saturating_mul(dpi) / 96;
        on_screen_bounds([
            left,
            top,
            left.saturating_add(size.0),
            top.saturating_add(size.1),
        ])
        .map(|rect| (rect.left, rect.top))
    });
    let position = position.unwrap_or_else(|| default_position(work, dpi, size));
    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    let outcome = run_window(
        instance,
        Launch {
            targets,
            active,
            visible,
            clean,
            position,
            size,
            profile: data_root.join("WebView2"),
            preferences,
            startup_opacity,
            store,
            saved,
            session_lock,
            boss_key,
            lock_key,
            data_root,
            disable_boss,
            group_ready: group_ready.clone(),
            icon_path,
        },
    );
    manager::close_all();
    APP.with(|state| state.borrow_mut().take());
    if let (Some(marker), Err(error)) = (group_ready, &outcome) {
        let _ = std::fs::write(marker.with_extension("error"), error.to_string());
    }
    CoUninitialize();
    outcome
}

unsafe fn run_window(instance: HINSTANCE, launch: Launch) -> Result<()> {
    let Launch {
        targets,
        active,
        visible,
        clean,
        position,
        size,
        profile,
        preferences,
        startup_opacity,
        store,
        saved,
        session_lock,
        boss_key,
        lock_key,
        data_root,
        disable_boss,
        group_ready,
        icon_path,
    } = launch;
    let opacity = startup_opacity
        .or(preferences.opacity)
        .unwrap_or(saved.opacity);
    let pinned = saved.pinned;
    ui::set_theme(preferences.dark_theme);
    let ad_filter = Rc::new(RefCell::new(adblock::Filter::new(&preferences.adblock)));
    let running_proxy =
        preferences::Proxy::parse(preferences.proxy.enabled, &preferences.proxy.address)
            .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    let icon_override = icon_path.is_some();
    let (icon_path, custom_icon) = match icon_path {
        Some(path) => {
            let path = if path.to_string_lossy().starts_with("pack://") {
                path
            } else {
                std::path::absolute(path).map_err(|err| Error::new(E_FAIL, err.to_string()))?
            };
            let icon =
                groups::load_icon(&path).map_err(|err| Error::new(E_FAIL, err.to_string()))?;
            (Some(path), Some(icon))
        }
        None => {
            let path = PathBuf::from(&preferences.icon);
            let (path, icon) = match groups::load_icon(&path) {
                Ok(icon) => (path, Some(icon)),
                Err(_) => {
                    let path = PathBuf::from(preferences::DEFAULT_ICON);
                    let icon = groups::load_icon(&path).ok();
                    (path, icon)
                }
            };
            (Some(path), icon)
        }
    };
    let icon = match custom_icon {
        Some(icon) => icon,
        None => LoadIconW(None, IDI_APPLICATION)?,
    };
    if RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hIcon: icon,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        lpszClassName: CLASS,
        ..Default::default()
    }) == 0
    {
        return Err(Error::from_thread());
    }
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW,
        CLASS,
        TITLE,
        WS_POPUP | WS_THICKFRAME | WS_SYSMENU | WS_CLIPCHILDREN,
        position.0,
        position.1,
        size.0,
        size.1,
        None,
        None,
        Some(instance),
        None,
    )?;
    instances::register(hwnd, &data_root).map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    SetLayeredWindowAttributes(hwnd, COLORREF(0), window_alpha(opacity), LWA_ALPHA)?;
    let mut tray = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let toolbar = Toolbar::create(hwnd, instance)?;
    SetWindowTextW(toolbar.opacity, &HSTRING::from(format!("{opacity}%")))?;
    SetWindowTextW(
        toolbar.slider_label,
        &HSTRING::from(format!("不透明度 {opacity}%")),
    )?;
    let boss_override = if disable_boss {
        Some(None)
    } else {
        boss_key.map(Some)
    };
    let lock_override = lock_key;
    let fallback = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
    let default_boss = Hotkey(MOD_ALT, u32::from(b'X'));
    let default_lock = Hotkey(MOD_CONTROL | MOD_ALT, u32::from(b'L'));
    let boss = boss_override.unwrap_or_else(|| {
        preferences
            .boss_enabled
            .then(|| Hotkey::parse(&preferences.boss_hotkey))
            .flatten()
    });
    let lock = lock_override.or_else(|| Hotkey::parse(&preferences.lock_hotkey));
    let boss_key = if boss.is_none() {
        None
    } else {
        register_hotkey(
            hwnd,
            boss.filter(|key| boss_override.is_some() || *key != default_boss),
            default_boss,
            Hotkey(fallback, u32::from(b'B')),
        )
    };
    let lock_key = lock.and_then(|key| {
        register_hotkey(
            hwnd,
            Some(key).filter(|key| lock_override.is_some() || *key != default_lock),
            default_lock,
            Hotkey(fallback, u32::from(b'L')),
        )
    });
    let tip = if (boss.is_none() || boss_key.is_some()) && (lock.is_none() || lock_key.is_some()) {
        "TrayChrome"
    } else {
        "TrayChrome · 有快捷键被占用，请用托盘菜单"
    };
    let title: Vec<_> = tip.encode_utf16().collect();
    tray.szTip[..title.len()].copy_from_slice(&title);
    if !Shell_NotifyIconW(NIM_ADD, &tray).as_bool() && group_ready.is_some() {
        return Err(Error::new(E_FAIL, "无法创建托盘图标"));
    }
    let script_watch = userscripts::watch(&data_root, hwnd, SCRIPTS_CHANGED).ok();
    APP.with(|state| {
        *state.borrow_mut() = Some(App {
            hwnd,
            instance,
            toolbar,
            tabs: Vec::new(),
            active: 0,
            next_tab: TAB_BUTTON,
            environment: None,
            preferences,
            preferences_snapshot: None,
            ad_filter,
            profile: profile.clone(),
            mode_generation: 0,
            zoom_open: false,
            find: find::Find::default(),
            running_proxy: running_proxy.clone(),
            proxy_restart: None,
            visible,
            locked: false,
            pinned,
            clean,
            opacity_preview: None,
            opacity,
            opacity_override: startup_opacity,
            boss_hidden: false,
            address_focus: matches!(
                targets[active].as_str(),
                "about:blank" | preferences::START_PAGE | preferences::BLANK_PAGE
            ),
            tray,
            store,
            saved,
            session_lock,
            normal_bounds: None,
            closed_tabs: Vec::new(),
            tab_drag: None,
            tab_wheel: None,
            mouse: window_mouse::Mouse::default(),
            data_root,
            boss_key,
            lock_key,
            boss_override,
            lock_override,
            pending_hotkeys: [
                boss_override.is_none() && boss.is_some() && boss_key.is_none(),
                lock_override.is_none() && lock.is_some() && lock_key.is_none(),
            ],
            group_switch: false,
            group_ready,
            startup_tabs: targets.len(),
            icon_path,
            icon_override,
            custom_icon,
            _script_watch: script_watch,
        });
    });
    if visible {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    mutate(|app| {
        app.shape();
        app.sync_topmost();
        app.layout();
        app.remember_bounds();
        app.sync_mouse_hook();
    });
    browser::begin(hwnd, &profile, targets, active, running_proxy.active())?;
    instances::schedule(hwnd);
    if SetTimer(Some(hwnd), preferences::TIMER, 650, None) == 0 {
        return Err(Error::from_thread());
    }

    let mut message = MSG::default();
    loop {
        let status = GetMessageW(&mut message, None, 0, 0).0;
        if status == -1 {
            return Err(Error::from_thread());
        }
        if status == 0 {
            break;
        }
        if (message.message == WM_KEYDOWN || message.message == WM_SYSKEYDOWN)
            && (message.hwnd == hwnd || IsChild(hwnd, message.hwnd).as_bool())
        {
            let action = shortcut(message.wParam.0 as u32);
            if let Some(action) = action {
                if message.lParam.0 & (1 << 30) == 0 {
                    mutate(|app| app.action(action));
                }
                continue;
            }
            let enter_address = APP.with(|state| {
                state
                    .borrow()
                    .as_ref()
                    .is_some_and(|app| app.toolbar.address == message.hwnd)
            });
            let zoom_open =
                APP.with(|state| state.borrow().as_ref().is_some_and(|app| app.zoom_open));
            if zoom_open && message.wParam.0 as u16 == VK_ESCAPE.0 {
                mutate(|app| app.close_zoom());
                continue;
            }
            if message.wParam.0 as u16 == VK_RETURN.0
                && APP.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .is_some_and(|app| app.toolbar.find_input == message.hwnd)
                })
            {
                let action = if GetKeyState(VK_SHIFT.0.into()) < 0 {
                    FIND_PREVIOUS
                } else {
                    FIND_NEXT
                };
                mutate(|app| app.find_action(action));
                continue;
            }
            if message.wParam.0 as u16 == VK_RETURN.0 {
                let enter_zoom = APP.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .is_some_and(|app| app.toolbar.zoom_input == message.hwnd)
                });
                if enter_zoom {
                    mutate(|app| app.commit_zoom());
                    continue;
                }
            }
            let key = message.wParam.0 as u16;
            if key == VK_ESCAPE.0 || key == VK_RETURN.0 {
                let slider_open = APP.with(|state| {
                    state.borrow().as_ref().is_some_and(|app| {
                        app.opacity_preview.is_some() && message.hwnd == app.toolbar.slider
                    })
                });
                if slider_open {
                    mutate(|app| app.action(END_PREVIEW));
                    continue;
                }
            }
            if enter_address && message.wParam.0 as u16 == VK_RETURN.0 {
                mutate(|app| app.action(GO));
                continue;
            }
            if message.wParam.0 as u16 == VK_TAB.0 && IsDialogMessageW(hwnd, &message).as_bool() {
                continue;
            }
        }
        let _ = TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    Ok(())
}

impl Hotkey {
    fn registration_id(self) -> i32 {
        // Use the combination as the ID so changing its action does not release the binding.
        (0x1000 | ((self.0 .0 & 0xf) << 8) | self.1) as i32
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parts = text
            .split('+')
            .map(|part| part.trim().to_ascii_uppercase())
            .collect::<Vec<_>>();
        let key = parts.pop()?;
        let key = match key.as_bytes() {
            [key] if key.is_ascii_alphanumeric() => u32::from(*key),
            _ => {
                let number = key.strip_prefix('F')?.parse::<u32>().ok()?;
                if !(1..=24).contains(&number) {
                    return None;
                }
                u32::from(VK_F1.0) + number - 1
            }
        };
        let mut modifiers = HOT_KEY_MODIFIERS(0);
        for modifier in parts {
            modifiers |= match modifier.as_str() {
                "CTRL" | "CONTROL" => MOD_CONTROL,
                "ALT" => MOD_ALT,
                "SHIFT" => MOD_SHIFT,
                "WIN" => MOD_WIN,
                _ => return None,
            };
        }
        (modifiers.0 != 0).then_some(Self(modifiers, key))
    }
}

unsafe fn bind_hotkey(hwnd: HWND, key: Hotkey) -> bool {
    RegisterHotKey(
        Some(hwnd),
        key.registration_id(),
        key.0 | MOD_NOREPEAT,
        key.1,
    )
    .is_ok()
}

unsafe fn unbind_hotkey(hwnd: HWND, key: Hotkey) {
    let _ = UnregisterHotKey(Some(hwnd), key.registration_id());
}

unsafe fn register_hotkey(
    hwnd: HWND,
    requested: Option<Hotkey>,
    primary: Hotkey,
    fallback: Hotkey,
) -> Option<Hotkey> {
    if let Some(shortcut) = requested {
        bind_hotkey(hwnd, shortcut).then_some(shortcut)
    } else {
        [primary, fallback]
            .into_iter()
            .find(|key| bind_hotkey(hwnd, *key))
    }
}

fn mutate(action: impl FnOnce(&mut App)) {
    APP.with(|cell| {
        if let Ok(mut state) = cell.try_borrow_mut() {
            if let Some(app) = state.as_mut() {
                action(app);
            }
        }
    });
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCALCSIZE | WM_NCPAINT => return LRESULT(0),
        WM_NCACTIVATE => return DefWindowProcW(hwnd, msg, wparam, LPARAM(-1)),
        WM_NCHITTEST => return ui::hit_test(hwnd, lparam),
        WM_ERASEBKGND => {
            ui::erase(hwnd, HDC(wparam.0 as *mut _));
            return LRESULT(1);
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            return ui::control_colors(HDC(wparam.0 as *mut _), msg == WM_CTLCOLOREDIT);
        }
        WM_DRAWITEM if wparam.0 != 0 => {
            ui::draw(&*(lparam.0 as *const DRAWITEMSTRUCT));
            return LRESULT(1);
        }
        WM_MEASUREITEM if wparam.0 == 0 && lparam.0 != 0 => {
            let item = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
            if item.CtlType == ODT_MENU && menu_theme::measure(hwnd, item) {
                return LRESULT(1);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_DRAWITEM if wparam.0 == 0 && lparam.0 != 0 => {
            let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
            if item.CtlType == ODT_MENU && menu_theme::draw(item) {
                return LRESULT(1);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_MENUCHAR => {
            if let Some(result) = menu_theme::mnemonic(HMENU(lparam.0 as *mut _), wparam.0 as u16) {
                return result;
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_HSCROLL => mutate(|app| {
            if lparam.0 == app.toolbar.slider.0 as isize {
                app.preview_opacity((wparam.0 & 0xffff) as u32);
            }
        }),
        MORE_MENU => more_menu(hwnd, wparam.0 == PROXY_MENU),
        BOOKMARK_MENU => library::bookmark_menu(hwnd),
        history::WRITE_FAILED => history::dispatch_failure(hwnd),
        navigation_history::REQUEST => navigation_history::request(hwnd, wparam.0),
        navigation_history::READY => navigation_history::show(hwnd),
        basic_auth::PROMPT => basic_auth::dispatch(hwnd),
        userscripts::XHR_STEP => userscripts::dispatch_http(hwnd),
        MANAGER_REPLY => manager::dispatch_replies(),
        INSTANCE_SNAPSHOT | INSTANCE_UPDATE => {
            let mut acknowledged = false;
            mutate(|app| {
                acknowledged = if msg == INSTANCE_UPDATE {
                    instances::apply(app, wparam.0, lparam.0 as usize).is_ok()
                } else {
                    // Pending controllers already have the tab's target URL.
                    !app.group_switch && !app.tabs.is_empty() && instances::publish(app).is_ok()
                };
            });
            return LRESULT(acknowledged as isize);
        }
        SCRIPTS_CHANGED => mutate(|app| app.refresh_user_scripts()),
        WM_TIMER if instances::timer(hwnd, wparam.0) => {}
        WM_TIMER if wparam.0 == preferences::TIMER => mutate(|app| {
            app.sync_preferences();
            manager::bookmarks_changed(&app.data_root);
        }),
        PROXY_EXITED | WM_TIMER if msg == PROXY_EXITED || wparam.0 == proxy::RESTART_TIMER => {
            if let Err(error) = proxy::finish_restart(hwnd, msg == PROXY_EXITED) {
                show_error(hwnd, &error);
            }
        }
        SCRIPT_INSTALL => {
            let url = SCRIPT_INSTALLS.with(|queue| queue.borrow_mut().pop());
            if let Some(url) = url {
                manager::open(Panel::Settings, Some(url));
            }
        }
        OPEN_PANEL if wparam.0 == SETTINGS => manager::open_window_settings(),
        OPEN_PANEL if wparam.0 == PROXY_SETTINGS => manager::open_browser_settings(),
        OPEN_PANEL if wparam.0 == ICON_SETTINGS => manager::open_icon_settings(),
        OPEN_PANEL if wparam.0 == AD_SETTINGS => manager::open_ad_settings(),
        OPEN_PANEL => manager::open(
            match wparam.0 {
                BOOKMARK_MANAGER => Panel::Bookmarks,
                HISTORY => Panel::History,
                GROUP_MANAGER => Panel::Groups,
                _ => Panel::Settings,
            },
            None,
        ),
        TAB_MENU => browser::tab_menu(hwnd, wparam.0),
        QUICK_FOCUS_CHANGED => mutate(|app| app.quick_focus_changed()),
        TAB_MODE_READY => mutate(|app| app.finish_mode(wparam.0, lparam.0)),
        TAB_PAGE_ZOOM => mutate(|app| app.refresh_zoom(wparam.0, lparam.0 != 0)),
        TAB_NATIVE_ZOOM => mutate(|app| app.native_zoom_changed(wparam.0)),
        WM_COMMAND => {
            if wparam.0 >> 16 == 0 {
                mutate(|app| app.action(wparam.0 & 0xffff));
            } else if wparam.0 & 0xffff == FIND_INPUT && wparam.0 >> 16 == EN_CHANGE as usize {
                SetTimer(Some(hwnd), find::TIMER, 200, None);
            }
        }
        ACTION => mutate(|app| app.action(wparam.0)),
        WM_HOTKEY => mutate(|app| {
            if app.group_switch {
                return;
            }
            let id = wparam.0 as i32;
            if app.boss_key.is_some_and(|key| key.registration_id() == id) {
                app.action(BOSS);
            } else if app.lock_key.is_some_and(|key| key.registration_id() == id) {
                app.action(LOCK);
            }
        }),
        TAB_DETAILS => mutate(|app| {
            app.refresh_tab(wparam.0, false);
            instances::schedule(app.hwnd);
        }),
        TAB_POPUP => {
            let popups = POPUPS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
            mutate(|app| {
                for popup in popups {
                    match popup {
                        browser::Popup::External(url) => {
                            if let Err(error) = window_settings::open_external(app.hwnd, &url) {
                                show_error(app.hwnd, &error);
                            }
                        }
                        browser::Popup::Tab(url, request) => app.open_popup(url, request),
                    }
                }
            });
        }
        TAB_POPUP_READY => mutate(|app| app.finish_popup(wparam.0)),
        TAB_WEB_CLOSE => mutate(|app| app.close_web_tab(wparam.0)),
        userscripts::NATIVE_ACTION => userscripts::dispatch_native(hwnd),
        PAGE_STATUS_CHANGED => mutate(|app| {
            if app.active_tab_id() == Some(wparam.0) {
                app.layout();
            }
        }),
        WM_MOUSEWHEEL if browser::scroll_tabs_at_cursor(hwnd, wparam, lparam) => {}
        window_mouse::BEGIN => mutate(|app| app.begin_clean_drag(lparam)),
        WM_MOUSEMOVE if window_mouse::moving() => mutate(|app| app.move_clean_drag()),
        WM_LBUTTONUP | WM_CAPTURECHANGED if window_mouse::moving() => {
            mutate(|app| app.end_clean_drag())
        }
        find::CHANGED => mutate(|app| app.update_find_count()),
        WM_TIMER if wparam.0 == find::TIMER => {
            let _ = KillTimer(Some(hwnd), find::TIMER);
            mutate(|app| app.start_find());
        }
        WM_TIMER if wparam.0 == browser_status::SLOW_TIMER => {
            let _ = KillTimer(Some(hwnd), browser_status::SLOW_TIMER);
            mutate(|app| app.layout());
        }
        WM_SIZE => mutate(|app| {
            app.shape();
            app.layout();
            app.remember_bounds();
            instances::schedule(app.hwnd);
        }),
        WM_MOVE => mutate(|app| {
            app.clear_link_status();
            app.on_move();
            app.remember_bounds();
            instances::schedule(app.hwnd);
        }),
        WM_ACTIVATE if wparam.0 & 0xffff != WA_INACTIVE as usize => {
            mutate(|app| {
                if let Some(id) = app.active_tab_id() {
                    let _ = PostMessageW(Some(hwnd), TAB_PAGE_ZOOM, WPARAM(id), LPARAM(1));
                }
            });
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_DPICHANGED => {
            let area = &*(lparam.0 as *const RECT);
            let _ = MoveWindow(
                hwnd,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                true,
            );
            mutate(|app| app.layout());
        }
        WM_GETMINMAXINFO => {
            let minmax = &mut *(lparam.0 as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            minmax.ptMinTrackSize = POINT {
                x: MIN_WIDTH * dpi / 96,
                y: MIN_HEIGHT * dpi / 96,
            };
        }
        WM_CLOSE => mutate(|app| app.hide(false)),
        TRAY if lparam.0 as u32 == WM_LBUTTONUP => mutate(|app| app.action(TRAY_SHOW)),
        TRAY if lparam.0 as u32 == WM_RBUTTONUP => tray_menu(hwnd),
        TRAY if lparam.0 as u32 == WM_MBUTTONUP => mutate(|app| {
            app.action(if GetKeyState(VK_CONTROL.0.into()) < 0 {
                ADD_INSTANCE
            } else {
                EXIT
            });
        }),
        WM_DESTROY => {
            mutate(|app| app.shutdown());
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

unsafe fn tray_menu(hwnd: HWND) {
    library::tray_menu(hwnd);
}

unsafe fn more_menu(hwnd: HWND, only_proxy: bool) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let anchor = APP.with(|state| {
        let state = state.borrow();
        let app = state.as_ref()?;
        let toolbar = &app.toolbar;
        let button = if only_proxy {
            toolbar.proxy
        } else {
            toolbar.more
        };
        let place_above = only_proxy || !app.bottom_toolbar().is_empty();
        if only_proxy {
            append_proxy_menu(menu, app.preferences.proxy.enabled);
        } else {
            for ((_, command), (label, checked)) in preferences::TOOLBAR_ITEMS.into_iter().zip([
                (w!("后退"), false),
                (w!("前进"), false),
                (w!("刷新"), false),
                (w!("收藏夹"), false),
                (w!("历史记录"), false),
                (w!("置顶"), app.pinned),
                (w!("缩放"), false),
                (w!("窗口透明度"), false),
                (w!("用默认浏览器打开"), false),
                (w!("手机模式"), app.preferences.mobile),
                (w!("暗色模式"), app.preferences.dark_theme),
                (w!("代理"), false),
                (w!("设置"), false),
            ]) {
                if app.bottom_toolbar().contains(&command) {
                    continue;
                }
                if command == PROXY_MENU {
                    if let Ok(child) = CreatePopupMenu() {
                        append_proxy_menu(child, app.preferences.proxy.enabled);
                        let label = if app.proxy_pending() {
                            w!("代理（等待重启）")
                        } else {
                            label
                        };
                        if AppendMenuW(menu, MF_POPUP, child.0 as usize, label).is_err() {
                            let _ = DestroyMenu(child);
                        }
                    }
                } else {
                    let _ = AppendMenuW(
                        menu,
                        MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED },
                        command,
                        label,
                    );
                }
            }
        }
        Some((button, place_above))
    });
    let Some((button, place_above)) = anchor else {
        let _ = DestroyMenu(menu);
        return;
    };
    let mut area = RECT::default();
    if GetWindowRect(button, &mut area).is_err() {
        let _ = DestroyMenu(menu);
        return;
    }
    let y = if place_above { area.top } else { area.bottom };
    let align = if place_above {
        TPM_BOTTOMALIGN
    } else {
        TPM_TOPALIGN
    };
    let selection = library::pick_themed(hwnd, menu, POINT { x: area.left, y }, align);
    if selection != 0 {
        mutate(|app| app.action(selection));
    }
}

unsafe fn append_proxy_menu(menu: HMENU, enabled: bool) {
    let _ = AppendMenuW(
        menu,
        MF_STRING | if enabled { MF_CHECKED } else { MF_UNCHECKED },
        PROXY_TOGGLE,
        w!("启用代理"),
    );
    let _ = AppendMenuW(menu, MF_STRING, PROXY_SETTINGS, w!("代理设置"));
    let _ = AppendMenuW(menu, MF_STRING, PROXY_RESTART, w!("重启实例（使代理生效）"));
}

impl App {
    fn bottom_toolbar(&self) -> Vec<usize> {
        preferences::TOOLBAR_ITEMS
            .iter()
            .filter(|(name, _)| self.preferences.bottom_toolbar.iter().any(|id| id == name))
            .map(|(_, command)| *command)
            .collect()
    }

    unsafe fn action(&mut self, action: usize) {
        match action {
            EXIT => {
                if let Err(error) = self.save_session() {
                    show_error(
                        self.hwnd,
                        &Error::new(E_FAIL, format!("Unable to save session: {error}")),
                    );
                }
                self.shutdown();
                let _ = DestroyWindow(self.hwnd);
            }
            LOCK => self.toggle_lock(),
            FIND | FIND_PREVIOUS | FIND_NEXT | FIND_CLOSE => self.find_action(action),
            DEVTOOLS => {
                if let Some(view) = self.active_core() {
                    if let Err(error) = view.OpenDevToolsWindow() {
                        show_error(self.hwnd, &error);
                    }
                }
            }
            SHOW_INSTANCE => self.show(),
            BOOKMARKS => {
                let _ = PostMessageW(Some(self.hwnd), BOOKMARK_MENU, WPARAM(0), LPARAM(0));
            }
            BOOKMARK_MANAGER | HISTORY | SETTINGS | SCRIPT_SETTINGS | GROUP_MANAGER
            | AD_SETTINGS | ICON_SETTINGS | PROXY_SETTINGS => {
                let _ = PostMessageW(Some(self.hwnd), OPEN_PANEL, WPARAM(action), LPARAM(0));
            }
            ADD_BOOKMARK => self.bookmark_current(),
            PROXY_MENU => {
                let _ = PostMessageW(Some(self.hwnd), MORE_MENU, WPARAM(PROXY_MENU), LPARAM(0));
            }
            OPEN_EXTERNAL => {
                if let Some(tab) = self.tabs.get(self.active) {
                    let url = tab.session_url();
                    if url != preferences::START_PAGE && data::is_http_url(&url) {
                        if let Err(error) = window_settings::open_external(self.hwnd, &url) {
                            show_error(self.hwnd, &error);
                        }
                    }
                }
            }
            ANIMATION | RESET_WINDOW | SHORTCUT | ADD_INSTANCE | RESTART_INSTANCE => {
                let result = match action {
                    ANIMATION => {
                        let enabled = !self.preferences.animation;
                        self.update_preferences(|prefs| prefs.animation = enabled)
                    }
                    RESET_WINDOW => self.reset_window(),
                    SHORTCUT => window_settings::create_page_shortcut(self).map(|path| {
                        let message =
                            HSTRING::from(format!("桌面快捷方式已创建\n{}", path.display()));
                        MessageBoxW(Some(self.hwnd), &message, TITLE, MB_OK | MB_ICONINFORMATION);
                    }),
                    ADD_INSTANCE => window_settings::add_instance(self),
                    _ => self.restart_instance(),
                };
                if let Err(error) = result {
                    show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                }
            }
            MOBILE => {
                let mobile = !self.preferences.mobile;
                if let Err(error) = self.update_preferences(|prefs| prefs.mobile = mobile) {
                    show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                }
            }
            DARK_THEME => {
                let dark = !self.preferences.dark_theme;
                if let Err(error) = self.update_preferences(|prefs| prefs.dark_theme = dark) {
                    show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                }
            }
            AD_BLOCK => {
                let enabled = !self.preferences.adblock.enabled;
                if let Err(error) = self.update_preferences(|prefs| prefs.adblock.enabled = enabled)
                {
                    show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                }
            }
            PROXY_TOGGLE => {
                let result = preferences::Proxy::parse(
                    !self.preferences.proxy.enabled,
                    &self.preferences.proxy.address,
                )
                .and_then(|proxy| self.update_preferences(|prefs| prefs.proxy = proxy));
                if let Err(error) = result {
                    show_error(self.hwnd, &Error::new(E_FAIL, error.to_string()));
                } else {
                    manager::proxy_toggled(self.preferences.proxy.enabled, self.proxy_pending());
                }
            }
            PROXY_RESTART => {
                if let Err(error) = self.begin_proxy_restart() {
                    show_error(self.hwnd, &error);
                }
            }
            ZOOM => {
                if self.zoom_open {
                    self.close_zoom();
                } else if self.visible && !self.clean && !self.locked {
                    if self.opacity_preview.is_some() {
                        self.commit_opacity_preview();
                        self.cancel_opacity_preview();
                    }
                    self.zoom_open = true;
                    self.update_zoom_input();
                    self.layout();
                    let _ = SetFocus(Some(self.toolbar.zoom_input));
                    SendMessageW(
                        self.toolbar.zoom_input,
                        EM_SETSEL,
                        Some(WPARAM(0)),
                        Some(LPARAM(-1)),
                    );
                }
            }
            ZOOM_DOWN | ZOOM_UP => {
                let step = if action == ZOOM_UP { 0.1 } else { -0.1 };
                let current = if self.zoom_open {
                    self.zoom_input_value().unwrap_or_else(|| self.page_zoom())
                } else {
                    self.page_zoom()
                };
                self.set_page_zoom(((current + step) * 100.0).round().clamp(30.0, 300.0) / 100.0);
            }
            ZOOM_RESET => self.set_page_zoom(self.preferences.default_zoom),
            BOSS | TRAY_SHOW => {
                if !self.visible
                    || IsIconic(self.hwnd).as_bool()
                    || (action == BOSS && !self.locked && self.is_window_covered())
                {
                    self.show();
                } else {
                    self.hide(action == BOSS);
                }
            }
            HIDE => self.hide(false),
            MORE => {
                let _ = PostMessageW(Some(self.hwnd), MORE_MENU, WPARAM(0), LPARAM(0));
            }
            CLEAN => {
                self.clean = !self.clean;
                self.sync_mouse_hook();
                self.cancel_opacity_preview();
                self.zoom_open = false;
                self.address_focus = false;
                self.layout();
                self.restore_focus();
            }
            PIN => {
                self.pinned = !self.pinned;
                self.sync_topmost();
            }
            OPACITY if self.visible && !self.clean && !self.locked => {
                self.zoom_open = false;
                if self.opacity_preview.is_some() {
                    self.commit_opacity_preview();
                    self.cancel_opacity_preview();
                    self.layout();
                } else {
                    self.opacity_preview = Some(OpacityPreview::new(self.opacity));
                    SendMessageW(
                        self.toolbar.slider,
                        TBM_SETPOS,
                        Some(WPARAM(1)),
                        Some(LPARAM(self.opacity.into())),
                    );
                    self.layout();
                    let _ = SetFocus(Some(self.toolbar.slider));
                }
            }
            END_PREVIEW if self.opacity_preview.is_some() => {
                self.commit_opacity_preview();
                self.cancel_opacity_preview();
                self.layout();
                let anchor = self.toolbar.quick_anchor(OPACITY, &self.bottom_toolbar());
                let _ = SetFocus(Some(anchor));
            }
            _ => self.browser_action(action),
        }
    }

    fn update_preferences(
        &mut self,
        apply: impl FnOnce(&mut preferences::Preferences),
    ) -> std::io::Result<()> {
        let updated = preferences::Preferences::update(&self.data_root, |prefs| {
            apply(prefs);
            Ok(())
        })?;
        unsafe { self.apply_preferences(updated) };
        Ok(())
    }

    unsafe fn zoom_input_value(&self) -> Option<f64> {
        let mut input = [0u16; 64];
        let length = GetWindowTextW(self.toolbar.zoom_input, &mut input) as usize;
        preferences::parse_zoom(&String::from_utf16_lossy(&input[..length]))
    }

    unsafe fn commit_zoom(&mut self) {
        if let Some(factor) = self.zoom_input_value() {
            self.set_page_zoom(factor);
            self.close_zoom();
        } else {
            self.update_zoom_input();
            SendMessageW(
                self.toolbar.zoom_input,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(-1)),
            );
        }
    }

    unsafe fn close_zoom(&mut self) {
        self.zoom_open = false;
        self.layout();
        self.restore_focus();
    }

    unsafe fn quick_focus_changed(&mut self) {
        let action = if self.zoom_open {
            ZOOM
        } else if self.opacity_preview.is_some() {
            OPACITY
        } else {
            return;
        };
        let anchor = self.toolbar.quick_anchor(action, &self.bottom_toolbar());
        if self.toolbar.quick_panel_has_focus(anchor) {
            return;
        }
        if self.zoom_open {
            self.zoom_open = false;
            if let Some(factor) = self
                .zoom_input_value()
                .filter(|factor| *factor != self.page_zoom())
            {
                self.set_page_zoom(factor);
            }
        } else {
            self.commit_opacity_preview();
            self.cancel_opacity_preview();
        }
        self.layout();
    }

    unsafe fn hide(&mut self, boss: bool) {
        self.hide_with_animation(boss, true);
    }

    unsafe fn hide_immediately(&mut self) {
        self.hide_with_animation(false, false);
    }

    unsafe fn hide_with_animation(&mut self, boss: bool, animate: bool) {
        basic_auth::cancel(self.hwnd);
        if self.visible {
            self.address_focus = GetFocus() == self.toolbar.address;
        }
        let _ = EndMenu();
        let _ = ReleaseCapture();
        self.cancel_opacity_preview();
        self.zoom_open = false;
        self.visible = false;
        self.sync_mouse_hook();
        self.clear_link_status();
        instances::schedule(self.hwnd);
        self.boss_hidden = boss && self.preferences.pause_on_boss;
        if self.boss_hidden {
            self.mute_tabs(true);
        }
        if !animate || !self.show_animation(true) {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.layout();
    }

    unsafe fn show(&mut self) {
        let animate = !self.visible && !IsIconic(self.hwnd).as_bool();
        self.visible = true;
        self.sync_mouse_hook();
        instances::schedule(self.hwnd);
        self.boss_hidden = false;
        self.layout();
        if !animate || !self.show_animation(false) {
            let _ = ShowWindow(
                self.hwnd,
                if self.locked {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_RESTORE
                },
            );
        }
        self.mute_tabs(false);
        if !self.locked {
            let _ = SetForegroundWindow(self.hwnd);
            self.restore_focus();
        }
    }

    unsafe fn toggle_lock(&mut self) {
        self.locked = !self.locked;
        self.sync_mouse_hook();
        if self.locked {
            self.clear_link_status();
            let _ = EndMenu();
            let _ = ReleaseCapture();
            self.tab_drag = None;
        }
        let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
        let mask = WS_EX_TRANSPARENT.0 as isize;
        let next = if self.locked {
            style | mask
        } else {
            style & !mask
        };
        SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, next);
        self.cancel_opacity_preview();
        self.zoom_open = false;
        self.apply_opacity();
        self.layout();
        let button = if self.locked {
            w!("解除锁定")
        } else {
            w!("锁定窗口")
        };
        let _ = SetWindowTextW(self.toolbar.lock, button);
        self.sync_topmost();
    }

    unsafe fn sync_topmost(&self) {
        let order = if self.locked || self.pinned {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            self.hwnd,
            Some(order),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = InvalidateRect(Some(self.toolbar.lock), None, false);
        let _ = InvalidateRect(Some(self.toolbar.pin), None, false);
        let _ = InvalidateRect(Some(self.hwnd), None, true);
    }

    unsafe fn apply_opacity(&self) {
        if let Err(error) = SetLayeredWindowAttributes(
            self.hwnd,
            COLORREF(0),
            window_alpha(self.displayed_opacity()),
            LWA_ALPHA,
        ) {
            show_error(self.hwnd, &error);
        }
    }

    unsafe fn remember_bounds(&mut self) {
        let mut rect = RECT::default();
        if !IsZoomed(self.hwnd).as_bool()
            && !IsIconic(self.hwnd).as_bool()
            && GetWindowRect(self.hwnd, &mut rect).is_ok()
        {
            self.normal_bounds = Some([rect.left, rect.top, rect.right, rect.bottom]);
        }
    }

    fn save_session(&mut self) -> std::io::Result<()> {
        if self.session_lock.is_none() {
            return Ok(());
        }
        if !self.tabs.is_empty() {
            self.saved.tabs = self.tabs.iter().map(Tab::session_url).collect();
            self.saved.active = self.active;
        } else if let Some(restart) = &self.proxy_restart {
            self.saved.tabs = restart.targets.clone();
            self.saved.active = restart.active;
        }
        self.saved.clean = self.clean;
        self.saved.pinned = self.pinned;
        self.saved.bounds = self.normal_bounds.or(self.saved.bounds);
        self.store.save(&self.saved)
    }

    unsafe fn shutdown(&mut self) {
        self.mouse.stop();
        let _ = KillTimer(Some(self.hwnd), preferences::TIMER);
        self.reset_find();
        basic_auth::cancel(self.hwnd);
        instances::remove(self.hwnd, &self.data_root);
        let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray);
        if let Some(icon) = self.custom_icon.take() {
            let _ = DestroyIcon(icon);
        }
        for key in [self.boss_key, self.lock_key].into_iter().flatten() {
            unbind_hotkey(self.hwnd, key);
        }
        for tab in self.tabs.drain(..) {
            tab.close();
        }
    }
}

fn window_alpha(opacity: u8) -> u8 {
    ((u16::from(opacity) * 255 + 50) / 100) as u8
}

fn default_position(work: RECT, dpi: i32, size: (i32, i32)) -> (i32, i32) {
    let margin = 20 * dpi / 96;
    (
        (work.right - size.0 - margin).max(work.left),
        (work.bottom - size.1 - margin).max(work.top),
    )
}

unsafe fn startup_screen(position: Option<(i32, i32)>) -> (RECT, i32) {
    let mut point = POINT::default();
    if let Some((x, y)) = position {
        point = POINT { x, y };
    } else {
        let _ = GetCursorPos(&mut point);
    }
    let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
    let mut work = RECT::default();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        work = info.rcWork;
    }
    let mut dpi = GetDpiForSystem().max(96);
    let mut vertical_dpi = dpi;
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical_dpi);
    (work, dpi as i32)
}

fn on_screen_bounds([left, top, right, bottom]: [i32; 4]) -> Option<RECT> {
    let rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    unsafe {
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let work = info.rcWork;
        let left = left.clamp(work.left, (work.right - 100).max(work.left));
        let top = top.clamp(work.top, (work.bottom - 60).max(work.top));
        Some(RECT {
            left,
            top,
            right: left + (right - rect.left),
            bottom: top + (bottom - rect.top),
        })
    }
}

unsafe fn show_error(hwnd: HWND, error: &Error) {
    diagnostics::write(format_args!("{error}"));
    let _ = MessageBoxW(
        Some(hwnd),
        &HSTRING::from(error.to_string()),
        TITLE,
        MB_ICONERROR,
    );
}

unsafe fn show_tray_notification(
    hwnd: HWND,
    title: &str,
    body: &str,
    flags: NOTIFY_ICON_INFOTIP_FLAGS,
) -> bool {
    let mut icon = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_INFO,
        dwInfoFlags: flags,
        ..Default::default()
    };
    copy_notification_text(&mut icon.szInfoTitle, title);
    copy_notification_text(&mut icon.szInfo, body);
    Shell_NotifyIconW(NIM_MODIFY, &icon).as_bool()
}

fn copy_notification_text(buffer: &mut [u16], text: &str) {
    let limit = buffer.len() - 1;
    for (index, ch) in text.encode_utf16().take(limit).enumerate() {
        if ch == 0 || (index + 1 == limit && (0xd800..=0xdbff).contains(&ch)) {
            buffer[index] = 0;
            return;
        }
        buffer[index] = ch;
    }
}

fn parse_pair(value: &str, separator: char) -> Option<(i32, i32)> {
    let (first, second) = value.split_once(separator)?;
    Some((first.parse().ok()?, second.parse().ok()?))
}

unsafe fn shortcut(key: u32) -> Option<usize> {
    let ctrl = GetKeyState(VK_CONTROL.0.into()) < 0;
    let alt = GetKeyState(VK_MENU.0.into()) < 0;
    let shift = GetKeyState(VK_SHIFT.0.into()) < 0;
    match (ctrl, alt, shift, key as u16) {
        (false, false, _, 0x72) => Some(if shift { FIND_PREVIOUS } else { FIND_NEXT }),
        (false, false, false, 0x7b) => Some(DEVTOOLS),
        (false, false, false, 0x1b)
            if APP.with(|state| {
                state.try_borrow().ok().is_some_and(|state| {
                    state.as_ref().is_some_and(|app| {
                        app.find.open && !app.zoom_open && app.opacity_preview.is_none()
                    })
                })
            }) =>
        {
            Some(FIND_CLOSE)
        }
        (true, false, _, 0x4c) => Some(ADDRESS),
        (true, false, true, 0x42) => Some(CLEAN),
        (true, false, false, 0x46) => Some(FIND),
        (true, false, true, 0x4f) => Some(BOOKMARKS),
        (true, false, true, 0xbc) => Some(SETTINGS),
        (true, false, _, 0xbb | 0x6b) => Some(ZOOM_UP),
        (true, false, _, 0xbd | 0x6d) => Some(ZOOM_DOWN),
        (true, false, false, 0x30 | 0x60) => Some(ZOOM_RESET),
        (true, false, false, 0x48) => Some(HISTORY),
        (true, false, false, 0x44) => Some(ADD_BOOKMARK),
        (true, false, false, 0x54) => Some(NEW),
        (true, false, true, 0x54) => Some(REOPEN),
        (true, false, false, 0x57) => Some(CLOSE),
        (true, false, false, 0x09) => Some(NEXT),
        (true, false, true, 0x09) => Some(PREVIOUS),
        (true, false, false, 0x52) | (false, false, false, 0x74) => Some(RELOAD),
        (false, true, false, 0x25) => Some(BACK),
        (false, true, false, 0x27) => Some(FORWARD),
        _ => None,
    }
}
