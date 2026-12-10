#![windows_subsystem = "windows"]

mod adblock;
mod basic_auth;
mod bookmarks;
mod browser;
mod browser_status;
mod chrome;
mod corners;
mod data;
mod diagnostics;
mod find;
mod groups;
mod history;
mod instances;
mod library;
mod manager;
mod migration;
mod navigation_history;
mod page_display;
mod preferences;
mod privacy;
mod privacy_wipe;
mod proxy;
mod release;
mod state;
mod tray_menu;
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
use webview2_com::Microsoft::Web::WebView2::Win32::{
    GetAvailableCoreWebView2BrowserVersionString, ICoreWebView2Environment,
};
use window_settings::{OpacityPreview, VisibilityFade};
use windows::{
    core::{w, Error, Result, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const CLASS: &str = "TrayChromeRustPrototype";
const TITLE: PCWSTR = w!("TrayChrome");
const TRAY: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;
const ACTION: u32 = WM_APP + 2;
const TAB_DETAILS: u32 = WM_APP + 3;
const TAB_POPUP: u32 = WM_APP + 4;
const OPEN_PANEL: u32 = WM_APP + 7;
const MANAGER_REPLY: u32 = WM_APP + 9;
const INSTANCE_UPDATE: u32 = WM_APP + 10;
const SCRIPT_INSTALL: u32 = WM_APP + 11;
const SCRIPTS_CHANGED: u32 = WM_APP + 12;
const TAB_MODE_READY: u32 = WM_APP + 13;
const TAB_PAGE_ZOOM: u32 = WM_APP + 14;
const TAB_NATIVE_ZOOM: u32 = WM_APP + 15;
const PROXY_EXITED: u32 = WM_APP + 16;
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
const PIN: usize = 21;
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
const PROXY_SETTINGS: usize = 51;
const FIND_PREVIOUS: usize = 53;
const FIND_NEXT: usize = 54;
const FIND_CLOSE: usize = 55;
const DEVTOOLS: usize = 56;
const TAB_BUTTON: usize = 100;
const MIN_WIDTH: i32 = 280;
const MIN_HEIGHT: i32 = 220;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static DEFERRED_COMMANDS: RefCell<Vec<(u32, WPARAM, LPARAM)>> = const { RefCell::new(Vec::new()) };
    static SCRIPT_INSTALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static POPUPS: RefCell<Vec<browser::Popup>> = const { RefCell::new(Vec::new()) };
}

struct App {
    hwnd: HWND,
    instance: HINSTANCE,
    chrome: chrome::Chrome,
    page_host: ui::PageHost,
    more_open: bool,
    more_height: f64,
    more_closing: Option<(u32, std::time::Instant)>,
    more_generation: u32,
    bookmark_sheet: Option<Value>,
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
    visibility_fade: Option<VisibilityFade>,
    visibility_serial: u32,
    locked: bool,
    pinned: bool,
    clean: bool,
    opacity_preview: Option<OpacityPreview>,
    opacity: u8,
    opacity_override: Option<u8>,
    boss_hidden: bool,
    privacy_locked: bool,
    privacy_epoch: u32,
    privacy_screen_ready: bool,
    privacy_hidden_at: Option<std::time::SystemTime>,
    privacy_last_clock: Option<std::time::SystemTime>,
    privacy_remaining: Option<u8>,
    privacy_feedback: Option<(u32, &'static str)>,
    privacy_wiping: bool,
    privacy_helper: Option<std::process::Child>,
    address_focus: bool,
    tray: NOTIFYICONDATAW,
    store: Store,
    saved: State,
    session_lock: Option<File>,
    normal_bounds: Option<[i32; 4]>,
    closed_tabs: Vec<(usize, String)>,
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
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == "--wipe-data") {
        let result = args
            .next()
            .filter(|_| args.next().is_none())
            .ok_or_else(|| preferences::invalid("隐私清理路径无效"))
            .and_then(|root| privacy_wipe::helper(&PathBuf::from(root)));
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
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
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let data_root = match directory_override
        .or_else(|| std::env::var_os("TRAYCHROME_STATE_DIR").map(PathBuf::from))
    {
        Some(path) => path,
        None => std::env::current_exe()
            .map_err(|error| Error::new(E_FAIL, format!("无法定位程序文件：{error}")))?
            .with_file_name("data"),
    };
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
    std::fs::create_dir_all(&data_root).map_err(|error| {
        Error::new(
            E_FAIL,
            format!("无法创建数据目录 {}：{error}", data_root.display()),
        )
    })?;
    let coordinator = privacy_wipe::Coordinator::new(&data_root).map_err(Error::from)?;
    let _privacy_session = coordinator.session().map_err(Error::from)?;
    if coordinator.pending().map_err(Error::from)? {
        privacy_wipe::spawn(&data_root).map_err(Error::from)?;
        return Ok(());
    }
    let preferences = preferences::Preferences::load(&data_root)
        .map_err(|error| Error::new(E_FAIL, format!("无法读取浏览器设置：{error}")))?;
    if privacy::remaining(&data_root, &preferences.privacy).map_err(Error::from)? == Some(0) {
        privacy_wipe::spawn(&data_root).map_err(Error::from)?;
        return Ok(());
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
    let mut version = PWSTR::null();
    let runtime = GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version);
    CoTaskMemFree(Some(version.0.cast()));
    if let Err(error) = runtime {
        if error.code() != ERROR_FILE_NOT_FOUND.to_hresult() {
            return Err(error);
        }
        diagnostics::write(format_args!("未找到可用的 WebView2 运行时：{error}"));
        if MessageBoxW(
            None,
            w!("未找到可用的 Microsoft Edge WebView2 运行时。\n\n点击“确定”打开微软官方下载页。安装后请重新启动 TrayChrome。"),
            TITLE,
            MB_OKCANCEL | MB_ICONWARNING,
        ) == IDOK
        {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let opened = window_settings::open_external(
                HWND::default(),
                "https://developer.microsoft.com/microsoft-edge/webview2/consumer/",
            );
            CoUninitialize();
            opened?;
        }
        std::process::exit(1);
    }
    corners::set_radius(preferences.corner_radius());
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
    let outcome = run_window(Launch {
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
    });
    manager::close_all();
    APP.with(|state| state.borrow_mut().take());
    if let (Some(marker), Err(error)) = (group_ready, &outcome) {
        let _ = std::fs::write(marker.with_extension("error"), error.to_string());
    }
    CoUninitialize();
    outcome
}

fn run_window(launch: Launch) -> Result<()> {
    let host = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            chrome::chrome,
            manager::manager_request,
            tray_menu::tray_menu_request
        ])
        .build(tauri::generate_context!())
        .map_err(chrome::error)?;
    let failure = Rc::new(RefCell::new(None));
    let startup_failure = failure.clone();
    let mut launch = Some(launch);
    host.run_return(move |handle, event| {
        if let tauri::RunEvent::Ready = event {
            if let Some(launch) = launch.take() {
                if let Err(error) = unsafe { create_window(handle, launch) } {
                    startup_failure.replace(Some(error));
                    handle.exit(1);
                }
            }
        }
    });
    let outcome = failure.borrow_mut().take().map_or(Ok(()), Err);
    outcome
}

unsafe fn create_window(handle: &tauri::AppHandle, launch: Launch) -> Result<()> {
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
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
                let path =
                    std::path::absolute(path).map_err(|err| Error::new(E_FAIL, err.to_string()))?;
                groups::local_icon(&data_root, &path)
            };
            let icon =
                groups::load_icon(&path).map_err(|err| Error::new(E_FAIL, err.to_string()))?;
            (Some(path), Some(icon))
        }
        None => {
            let path = groups::local_icon(&data_root, preferences.icon.as_ref());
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
    let chrome = chrome::Chrome::new(handle)?;
    let hwnd = chrome.hwnd()?;
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    SetWindowLongPtrW(
        hwnd,
        GWL_EXSTYLE,
        style | (WS_EX_LAYERED | WS_EX_TOOLWINDOW).0 as isize,
    );
    let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
    let style = (style & !WS_OVERLAPPEDWINDOW.0 as isize)
        | (WS_POPUP | WS_THICKFRAME | WS_SYSMENU | WS_CLIPCHILDREN).0 as isize;
    SetWindowLongPtrW(hwnd, GWL_STYLE, style);
    if !SetWindowSubclass(hwnd, Some(window_proc), 1, 0).as_bool() {
        return Err(Error::from_thread());
    }
    let padding = ui::physical(ui::WINDOW_GUTTER, startup_screen(Some(position)).1);
    SetWindowPos(
        hwnd,
        None,
        position.0 - padding,
        position.1 - padding,
        size.0 + padding * 2,
        size.1 + padding * 2,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
    )?;
    let page_host = ui::PageHost::new(hwnd, instance)?;
    SendMessageW(
        hwnd,
        WM_SETICON,
        Some(WPARAM(ICON_SMALL as usize)),
        Some(LPARAM(icon.0 as isize)),
    );
    instances::register(hwnd, &data_root).map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    let alpha = if preferences.privacy.enabled() {
        u8::MAX
    } else {
        window_alpha(opacity)
    };
    SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA)?;
    window_mouse::passthrough::attach_browser(hwnd)?;
    let mut tray = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY,
        hIcon: icon,
        ..Default::default()
    };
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
    let privacy_locked = preferences.privacy.enabled();
    let privacy_remaining =
        privacy::remaining(&data_root, &preferences.privacy).map_err(Error::from)?;
    privacy::set_locked(privacy_locked);
    APP.with(|state| {
        *state.borrow_mut() = Some(App {
            hwnd,
            instance,
            chrome,
            page_host,
            more_open: false,
            more_height: 0.0,
            more_closing: None,
            more_generation: 0,
            bookmark_sheet: None,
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
            visibility_fade: None,
            visibility_serial: 0,
            locked: false,
            pinned,
            clean,
            opacity_preview: None,
            opacity,
            opacity_override: startup_opacity,
            boss_hidden: false,
            privacy_locked,
            privacy_epoch: u32::from(privacy_locked),
            privacy_screen_ready: false,
            privacy_hidden_at: None,
            privacy_last_clock: None,
            privacy_remaining,
            privacy_feedback: None,
            privacy_wiping: false,
            privacy_helper: None,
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
        app.sync_topmost();
        app.layout();
        app.remember_bounds();
        app.sync_mouse_hook();
    });
    if privacy_remaining == Some(0) {
        mutate(|app| app.start_privacy_wipe());
        return Ok(());
    }
    browser::begin(hwnd, &profile, targets, active, running_proxy.active())?;
    instances::schedule(hwnd);
    if SetTimer(Some(hwnd), preferences::TIMER, 650, None) == 0 {
        return Err(Error::from_thread());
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
        let Ok(mut state) = cell.try_borrow_mut() else {
            return;
        };
        let Some(app) = state.as_mut() else { return };
        let hwnd = app.hwnd;
        action(app);
        drop(state);

        let commands = DEFERRED_COMMANDS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
        for (msg, wparam, lparam) in commands {
            let _ = unsafe { PostMessageW(Some(hwnd), msg, wparam, lparam) };
        }
    });
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // Win32 and WebView2 can dispatch commands while a window update is in progress.
    // Replay those commands when the update releases App.
    if matches!(
        msg,
        ACTION
            | privacy_wipe::EXIT_FOR_WIPE
            | WM_HOTKEY
            | WM_CLOSE
            | TRAY
            | chrome::REQUEST
            | chrome::PAGE_CLICKED
            | chrome::EXIT_WINDOW
            | manager::REQUEST
            | tray_menu::REQUEST
            | navigation_history::READY
    ) && APP.with(|state| state.try_borrow_mut().is_err())
    {
        DEFERRED_COMMANDS.with(|queue| queue.borrow_mut().push((msg, wparam, lparam)));
        return LRESULT(0);
    }

    match msg {
        WM_NCCALCSIZE | WM_NCPAINT => return LRESULT(0),
        // Preserve activation events without repainting a system frame into the transparent shell.
        WM_NCACTIVATE => return DefSubclassProc(hwnd, msg, wparam, LPARAM(-1)),
        WM_NCHITTEST => return ui::hit_test(hwnd, lparam),
        WM_ERASEBKGND => {
            ui::erase(hwnd, HDC(wparam.0 as *mut _));
            return LRESULT(1);
        }
        privacy_wipe::EXIT_FOR_WIPE => mutate(|app| app.exit_for_privacy_wipe()),
        chrome::INITIALIZE if !privacy::wiping() => browser::finish_begin(hwnd),
        chrome::REQUEST => chrome::dispatch(hwnd),
        manager::REQUEST => manager::dispatch_requests(),
        tray_menu::REQUEST => tray_menu::dispatch(hwnd),
        chrome::PAGE_CLICKED if !privacy::locked() => mutate(|app| app.dismiss_chrome()),
        chrome::PAGE_FOCUSED => mutate(|app| {
            if !app.privacy_locked
                && app.active_tab_id() == Some(wparam.0)
                && !app.chrome.has_focus()
            {
                app.chrome.cancel_focus();
                app.address_focus = false;
                app.dismiss_chrome();
            }
        }),
        history::WRITE_FAILED => history::dispatch_failure(hwnd),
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
        WM_TIMER if wparam.0 == window_settings::VISIBILITY_TIMER => {
            mutate(|app| app.check_visibility_timeout());
        }
        WM_TIMER if wparam.0 == tray_menu::CLOSE_TIMER => tray_menu::close_timeout(hwnd),
        WM_TIMER if wparam.0 == chrome::SHEET_FRAME_TIMER => mutate(|app| {
            app.layout();
        }),
        WM_TIMER if wparam.0 == chrome::MORE_CLOSE_TIMER => mutate(|app| {
            if app
                .more_closing
                .is_some_and(|(_, deadline)| std::time::Instant::now() >= deadline)
            {
                app.finish_more_close();
                app.layout();
            }
        }),
        WM_TIMER if wparam.0 == preferences::TIMER => mutate(|app| {
            if app.privacy_wiping {
                return;
            }
            app.sync_preferences();
            app.check_privacy_timeout();
            app.refresh_privacy_attempts();
            if !app.privacy_locked {
                manager::bookmarks_changed(&app.data_root);
            }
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
        TAB_MODE_READY => mutate(|app| app.finish_mode(wparam.0, lparam.0)),
        TAB_PAGE_ZOOM => mutate(|app| app.refresh_zoom(wparam.0, lparam.0 != 0)),
        TAB_NATIVE_ZOOM => mutate(|app| app.native_zoom_changed(wparam.0)),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(action) = shortcut(wparam.0 as u32) {
                if lparam.0 & (1 << 30) == 0 {
                    mutate(|app| app.action(action));
                }
            } else {
                return DefSubclassProc(hwnd, msg, wparam, lparam);
            }
        }
        ACTION => mutate(|app| app.action(wparam.0)),
        WM_HOTKEY if wparam.0 == tray_menu::ESCAPE_HOTKEY as usize => tray_menu::escape(hwnd),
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
            app.refresh_tab(wparam.0);
            instances::schedule(app.hwnd);
        }),
        TAB_POPUP => {
            let popups = POPUPS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
            mutate(|app| {
                if app.privacy_locked {
                    return;
                }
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
        TAB_WEB_CLOSE if !privacy::locked() => mutate(|app| app.close_web_tab(wparam.0)),
        userscripts::NATIVE_ACTION => userscripts::dispatch_native(hwnd),
        PAGE_STATUS_CHANGED => mutate(|app| {
            if app.active_tab_id() == Some(wparam.0) {
                app.layout();
            }
        }),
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
        WM_TIMECHANGE | WM_POWERBROADCAST => {
            mutate(|app| app.check_privacy_timeout());
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
        WM_SIZE => {
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            mutate(|app| {
                if wparam.0 == SIZE_MINIMIZED as usize && app.preferences.privacy.enabled() {
                    app.hide_with_animation(false, false);
                }
                app.layout();
                app.remember_bounds();
                instances::schedule(app.hwnd);
            });
            return result;
        }
        WM_MOVE => {
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            mutate(|app| {
                app.clear_link_status();
                app.on_move();
                app.layout();
                app.remember_bounds();
                instances::schedule(app.hwnd);
            });
            return result;
        }
        WM_ACTIVATE if wparam.0 & 0xffff != WA_INACTIVE as usize => {
            mutate(|app| {
                if let Some(id) = app.active_tab_id() {
                    let _ = PostMessageW(Some(hwnd), TAB_PAGE_ZOOM, WPARAM(id), LPARAM(1));
                }
            });
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
        WM_DPICHANGED => {
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            mutate(|app| {
                app.layout();
                app.remember_bounds();
            });
            return result;
        }
        WM_GETMINMAXINFO => {
            let result = DefSubclassProc(hwnd, msg, wparam, lparam);
            let minmax = &mut *(lparam.0 as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            minmax.ptMinTrackSize = POINT {
                x: ui::physical(MIN_WIDTH, dpi) + ui::physical(ui::WINDOW_GUTTER, dpi) * 2,
                y: ui::physical(MIN_HEIGHT, dpi) + ui::physical(ui::WINDOW_GUTTER, dpi) * 2,
            };
            return result;
        }
        WM_CLOSE => mutate(|app| app.hide(false)),
        TRAY if lparam.0 as u32 == WM_LBUTTONUP => mutate(|app| app.action(TRAY_SHOW)),
        TRAY if matches!(lparam.0 as u32, WM_RBUTTONDOWN | WM_RBUTTONDBLCLK) => {
            // Explorer can omit the button-up callback when the pointer leaves the icon.
            tray_menu::focus_webview()
        }
        TRAY if lparam.0 as u32 == WM_RBUTTONUP => library::tray_menu(hwnd),
        TRAY if lparam.0 as u32 == WM_MBUTTONUP => mutate(|app| {
            app.action(if GetKeyState(VK_CONTROL.0.into()) < 0 {
                ADD_INSTANCE
            } else {
                EXIT
            });
        }),
        chrome::EXIT_WINDOW => {
            tray_menu::close(hwnd);
            manager::close_all();
            mutate(|app| {
                app.chrome.close_view();
                let _ = app.chrome.window.destroy();
            });
        }
        WM_DESTROY => {
            mutate(|app| app.shutdown());
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
        _ => return DefSubclassProc(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

unsafe fn proxy_menu(hwnd: HWND, anchor: tray_menu::Anchor) {
    let enabled = APP.with(|state| {
        state
            .borrow()
            .as_ref()
            .is_some_and(|app| app.preferences.proxy.enabled)
    });
    use tray_menu::Item;
    let items = vec![
        Item::command("启用代理", PROXY_TOGGLE).with_check(enabled),
        Item::command("代理设置", PROXY_SETTINGS),
        Item::command("重启实例（使代理生效）", PROXY_RESTART),
    ];
    tray_menu::open(
        hwnd,
        tray_menu::Menu::Proxy,
        Some(anchor),
        items,
        |selection, _| {
            mutate(|app| app.action(selection));
        },
    );
}

impl App {
    unsafe fn action(&mut self, action: usize) {
        if self.privacy_wiping
            || (self.privacy_locked
                && !matches!(action, EXIT | BOSS | TRAY_SHOW | SHOW_INSTANCE | HIDE))
        {
            return;
        }
        match action {
            EXIT => {
                if self.privacy_remaining != Some(0) {
                    if let Err(error) = self.save_session() {
                        show_error(
                            self.hwnd,
                            &Error::new(E_FAIL, format!("Unable to save session: {error}")),
                        );
                    }
                }
                // Native destruction sends WM_DESTROY synchronously.
                let _ = PostMessageW(Some(self.hwnd), chrome::EXIT_WINDOW, WPARAM(0), LPARAM(0));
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
            BOOKMARKS => self.toggle_bookmarks(),
            BOOKMARK_MANAGER | HISTORY | SETTINGS | SCRIPT_SETTINGS | GROUP_MANAGER
            | AD_SETTINGS | ICON_SETTINGS | PROXY_SETTINGS => {
                let _ = PostMessageW(Some(self.hwnd), OPEN_PANEL, WPARAM(action), LPARAM(0));
            }
            ADD_BOOKMARK => self.bookmark_current(),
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
                        corners::message_box(
                            Some(self.hwnd),
                            &message,
                            TITLE,
                            MB_OK | MB_ICONINFORMATION,
                        );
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
                    self.layout();
                    self.chrome.focus("zoom-input");
                }
            }
            ZOOM_DOWN | ZOOM_UP => {
                let step = if action == ZOOM_UP { 0.1 } else { -0.1 };
                let current = self.page_zoom();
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
            MORE if self.visible && !self.clean && !self.locked => {
                if self.more_open && self.more_sheet() {
                    self.dismiss_chrome();
                } else {
                    if !self.sheet_open() && self.more_closing.is_none() {
                        self.more_height = 0.0;
                    }
                    self.finish_more_close();
                    self.bookmark_sheet = None;
                    self.zoom_open = false;
                    self.more_open = true;
                    if self.opacity_preview.is_some() {
                        self.commit_opacity_preview();
                        self.cancel_opacity_preview();
                    } else {
                        self.layout();
                    }
                    self.chrome.focus("more");
                }
            }
            CLEAN => {
                self.clean = !self.clean;
                self.sync_mouse_hook();
                self.dismiss_chrome();
                self.address_focus = false;
                self.layout();
                self.restore_focus();
            }
            PIN => {
                self.pinned = !self.pinned;
                self.sync_topmost();
                self.layout();
            }
            OPACITY if self.visible && !self.clean && !self.locked => {
                if self.opacity_preview.is_some() {
                    self.close_opacity();
                } else {
                    if !(self.more_open && self.more_sheet()) {
                        self.dismiss_chrome();
                    }
                    self.opacity_preview = Some(OpacityPreview::new(self.opacity));
                    self.layout();
                    self.chrome.focus("opacity-slider");
                }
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

    unsafe fn close_zoom(&mut self) {
        self.zoom_open = false;
        self.layout();
        self.focus_after_sheet();
    }

    unsafe fn close_opacity(&mut self) {
        self.commit_opacity_preview();
        self.cancel_opacity_preview();
        self.focus_after_sheet();
    }

    unsafe fn focus_after_sheet(&self) {
        if self.more_open {
            self.chrome.focus("more");
        } else {
            self.restore_focus();
        }
    }

    fn sheet_open(&self) -> bool {
        self.more_open
            || self.bookmark_sheet.is_some()
            || self.zoom_open
            || self.opacity_preview.is_some()
    }

    fn more_sheet(&self) -> bool {
        self.bookmark_sheet.is_none()
            && !self.zoom_open
            && self.opacity_preview.is_none()
            && (self.more_open || self.more_closing.is_some())
    }

    unsafe fn finish_more_close(&mut self) {
        if self.more_closing.take().is_some() {
            let _ = KillTimer(Some(self.hwnd), chrome::MORE_CLOSE_TIMER);
        }
    }

    unsafe fn dismiss_chrome(&mut self) {
        let open = self.sheet_open();
        if self.more_open
            && self.more_sheet()
            && self.more_height > 0.0
            && self.animations_enabled()
            && self.visible
            && !self.clean
            && !self.locked
            && self.proxy_restart.is_none()
            && SetTimer(Some(self.hwnd), chrome::MORE_CLOSE_TIMER, 250, None) != 0
        {
            self.more_generation = self.more_generation.wrapping_add(1);
            self.more_closing = Some((
                self.more_generation,
                std::time::Instant::now() + std::time::Duration::from_millis(240),
            ));
        }
        self.more_open = false;
        self.bookmark_sheet = None;
        self.zoom_open = false;
        if self.opacity_preview.is_some() {
            self.commit_opacity_preview();
            self.cancel_opacity_preview();
        }
        if open {
            self.layout();
        }
    }

    unsafe fn hide(&mut self, boss: bool) {
        self.hide_with_animation(boss, true);
    }

    unsafe fn hide_immediately(&mut self) {
        self.hide_with_animation(false, false);
    }

    unsafe fn hide_with_animation(&mut self, boss: bool, animate: bool) {
        if !self.visible && animate {
            return;
        }
        basic_auth::cancel(self.hwnd);
        if self.visible {
            self.address_focus = self.chrome.address_has_focus();
            self.privacy_hidden_at = Some(std::time::SystemTime::now());
            self.privacy_last_clock = self.privacy_hidden_at;
        }
        let _ = EndMenu();
        navigation_history::invalidate();
        tray_menu::dismiss();
        let _ = ReleaseCapture();
        self.boss_hidden = boss && self.preferences.pause_on_boss;
        if self.boss_hidden {
            self.mute_tabs(true);
        }
        self.visible = false;
        self.check_privacy_timeout();
        self.sync_mouse_hook();
        instances::schedule(self.hwnd);
        if !animate
            || (self.privacy_locked && !self.privacy_screen_ready)
            || !self.begin_visibility_fade(0)
        {
            self.finish_visibility_fade();
        }
    }

    unsafe fn finish_hide(&mut self) {
        let _ = ShowWindow(self.hwnd, SW_HIDE);
        self.finish_more_close();
        self.zoom_open = false;
        self.more_open = false;
        self.bookmark_sheet = None;
        self.clear_link_status();
        self.cancel_opacity_preview();
    }

    unsafe fn show(&mut self) {
        if self.privacy_wiping {
            return;
        }
        self.sync_preferences();
        self.check_privacy_timeout();
        self.refresh_privacy_attempts();
        if self.privacy_wiping {
            return;
        }
        self.privacy_hidden_at = None;
        self.privacy_last_clock = None;
        let was_visible = self.visible;
        self.visible = true;
        self.sync_mouse_hook();
        instances::schedule(self.hwnd);
        self.boss_hidden = false;
        if !was_visible && !self.begin_visibility_fade(u8::MAX) {
            self.apply_opacity();
        }
        self.layout();
        if !IsWindowVisible(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
            let _ = ShowWindow(
                self.hwnd,
                if self.locked && !self.privacy_locked {
                    SW_SHOWNOACTIVATE
                } else if IsIconic(self.hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
        }
        if !self.privacy_locked {
            self.mute_tabs(false);
        }
        if !self.locked || self.privacy_locked {
            let _ = SetForegroundWindow(self.hwnd);
            self.restore_focus();
        }
    }

    unsafe fn toggle_lock(&mut self) {
        if self.visibility_fade.is_some() {
            self.finish_visibility_fade();
        }
        self.locked = !self.locked;
        self.sync_mouse_hook();
        if self.locked {
            browser::dismiss_tab_menus();
            self.clear_link_status();
            let _ = EndMenu();
            let _ = ReleaseCapture();
        }
        window_mouse::passthrough::set_browser_locked(self.locked);
        self.cancel_opacity_preview();
        self.zoom_open = false;
        self.finish_more_close();
        self.more_open = false;
        self.bookmark_sheet = None;
        self.apply_opacity();
        self.layout();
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
        let _ = InvalidateRect(Some(self.hwnd), None, true);
    }

    unsafe fn apply_opacity(&self) {
        let opacity = if self.privacy_locked {
            u16::from(u8::MAX)
        } else {
            u16::from(window_alpha(self.displayed_opacity()))
        };
        let alpha = self.visibility_fade.as_ref().map_or(opacity, |fade| {
            let blended = (opacity * u16::from(fade.level) + 127) / 255;
            // Keep the WebViews painting while the first frame is effectively transparent.
            blended.max(u16::from(opacity > 0))
        });
        if let Err(error) =
            SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha as u8, LWA_ALPHA)
        {
            show_error(self.hwnd, &error);
        }
    }

    unsafe fn remember_bounds(&mut self) {
        if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
            return;
        }
        if let Ok(rect) = ui::content_bounds(self.hwnd) {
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
        self.cancel_visibility_fade();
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
    let margin = ui::physical(ui::WINDOW_GUTTER, dpi);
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
    if privacy::locked() && !hwnd.is_invalid() {
        return;
    }
    let _ = corners::message_box(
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
                    state
                        .as_ref()
                        .is_some_and(|app| app.find.open && !app.sheet_open())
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
