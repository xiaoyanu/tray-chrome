#![windows_subsystem = "windows"]

mod adblock;
mod basic_auth;
mod bookmarks;
mod browser;
mod data;
mod groups;
mod history;
mod instances;
mod library;
mod manager;
mod page_display;
mod preferences;
mod proxy;
mod state;
mod ui;
mod userscripts;

use browser::Tab;
use manager::Panel;
use serde_json::{json, Value};
use state::{State, Store};
use std::{cell::RefCell, os::windows::ffi::OsStrExt, rc::Rc};
use std::{fs::File, path::PathBuf};
use ui::Toolbar;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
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
const ZOOM_FOCUS_CHANGED: u32 = WM_APP + 17;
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
const TAB_BUTTON: usize = 100;
const MIN_WIDTH: i32 = 280;
const MIN_HEIGHT: i32 = 220;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static SCRIPT_INSTALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static POPUPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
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
    ad_filter: Rc<RefCell<adblock::Filter>>,
    profile: PathBuf,
    mode_generation: isize,
    zoom_open: bool,
    running_proxy: preferences::Proxy,
    proxy_restart: Option<proxy::Restart>,
    visible: bool,
    locked: bool,
    pinned: bool,
    clean: bool,
    opacity_preview: Option<u8>,
    opacity: u8,
    boss_hidden: bool,
    address_focus: bool,
    tray: NOTIFYICONDATAW,
    store: Store,
    saved: State,
    session_lock: Option<File>,
    normal_bounds: Option<[i32; 4]>,
    closed_tabs: Vec<String>,
    tab_drag: Option<(usize, i32)>,
    data_root: PathBuf,
    boss_key: Option<Hotkey>,
    lock_key: Option<Hotkey>,
    group_switch: bool,
    group_ready: Option<PathBuf>,
    startup_tabs: usize,
    icon_path: Option<PathBuf>,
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
    if let Err(error) = unsafe { run() } {
        unsafe { show_error(HWND::default(), &error) };
    }
}

unsafe fn run() -> Result<()> {
    let mut url = None;
    let mut extra_tabs = Vec::new();
    let mut visible = true;
    let mut clean = None;
    let mut boss_key = None;
    let mut lock_key = None;
    let mut disable_boss = false;
    let mut group_ready = None;
    let mut launch_group = None;
    let mut directory_override = None;
    let mut icon_path = None;
    let mut group_size = None;
    let mut group_position = None;
    let mut position = None;
    let mut size = None;
    let mut args = std::env::args().skip(1);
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
            "--hidden" => visible = false,
            "--open" => visible = true,
            "--clean" => clean = Some(true),
            "--unclean" => clean = Some(false),
            "--no-instance-hotkey" => disable_boss = true,
            "--group-ready" => group_ready = args.next().map(PathBuf::from),
            "--data-directory" => directory_override = args.next().map(PathBuf::from),
            "--launch-app-group" => launch_group = args.next(),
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

    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let local = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("TEMP"))
        .ok_or_else(|| Error::new(E_FAIL, "No local directory for TrayChrome"))?;
    let directory = PathBuf::from(local).join("TrayChromeRustPrototype");
    let data_root = directory_override
        .or_else(|| std::env::var_os("TRAYCHROME_STATE_DIR").map(PathBuf::from))
        .unwrap_or_else(|| directory.clone());
    if let Some(id) = launch_group {
        return std::env::current_exe()
            .and_then(|exe| groups::launch(&data_root, &id, &exe))
            .map_err(|err| Error::new(E_FAIL, err.to_string()));
    }
    let store = Store::new(data_root.clone());
    let restore = url.is_none() && extra_tabs.is_empty();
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
        let mut targets = vec![url.unwrap_or_else(|| "about:blank".into())];
        targets.extend(extra_tabs);
        (targets, 0)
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
    let margin = 20 * dpi / 96;
    let position = position.unwrap_or_else(|| {
        (
            (work.right - size.0 - margin).max(work.left),
            (work.bottom - size.1 - margin).max(work.top),
        )
    });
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
            profile: directory.join("WebView2"),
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
    let opacity = saved.opacity;
    let preferences = preferences::Preferences::load(&data_root)
        .map_err(|error| Error::new(E_FAIL, format!("无法读取浏览器设置：{error}")))?;
    ui::set_theme(preferences.dark_theme);
    let ad_filter = Rc::new(RefCell::new(adblock::Filter::new(&preferences.adblock)));
    let running_proxy =
        preferences::Proxy::parse(preferences.proxy.enabled, &preferences.proxy.address)
            .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    let custom_icon = icon_path
        .as_deref()
        .map(groups::load_icon)
        .transpose()
        .map_err(|err| Error::new(E_FAIL, err.to_string()))?;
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
    SetLayeredWindowAttributes(hwnd, COLORREF(0), window_alpha(opacity), LWA_ALPHA)?;
    let mut tray = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let toolbar = Toolbar::create(hwnd, instance)?;
    SetWindowTextW(toolbar.opacity, &HSTRING::from(format!("{opacity}%")))?;
    let fallback = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
    let boss_key = if disable_boss {
        None
    } else {
        register_hotkey(
            hwnd,
            BOSS,
            boss_key,
            Hotkey(MOD_ALT, u32::from(b'X')),
            Hotkey(fallback, u32::from(b'B')),
        )
    };
    let lock_key = register_hotkey(
        hwnd,
        LOCK,
        lock_key,
        Hotkey(MOD_CONTROL | MOD_ALT, u32::from(b'L')),
        Hotkey(fallback, u32::from(b'L')),
    );
    let tip = if (disable_boss || boss_key.is_some()) && lock_key.is_some() {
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
            ad_filter,
            profile: profile.clone(),
            mode_generation: 0,
            zoom_open: false,
            running_proxy: running_proxy.clone(),
            proxy_restart: None,
            visible,
            locked: false,
            pinned: false,
            clean,
            opacity_preview: None,
            opacity,
            boss_hidden: false,
            address_focus: targets[active] == "about:blank",
            tray,
            store,
            saved,
            session_lock,
            normal_bounds: None,
            closed_tabs: Vec::new(),
            tab_drag: None,
            data_root,
            boss_key,
            lock_key,
            group_switch: false,
            group_ready,
            startup_tabs: targets.len(),
            icon_path,
            custom_icon,
            _script_watch: script_watch,
        });
    });
    if visible {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    mutate(|app| {
        ui::shape(app.hwnd);
        app.layout();
        app.remember_bounds();
    });
    browser::begin(hwnd, &profile, targets, active, running_proxy.active())?;
    instances::schedule(hwnd);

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
            if message.wParam.0 as u16 == VK_ESCAPE.0 {
                let slider_open = APP.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .is_some_and(|app| app.opacity_preview.is_some())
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

unsafe fn bind_hotkey(hwnd: HWND, action: usize, Hotkey(mods, key): Hotkey) -> bool {
    RegisterHotKey(Some(hwnd), action as i32, mods | MOD_NOREPEAT, key).is_ok()
}

unsafe fn register_hotkey(
    hwnd: HWND,
    action: usize,
    requested: Option<Hotkey>,
    primary: Hotkey,
    fallback: Hotkey,
) -> Option<Hotkey> {
    if let Some(shortcut) = requested {
        bind_hotkey(hwnd, action, shortcut).then_some(shortcut)
    } else {
        [primary, fallback]
            .into_iter()
            .find(|key| bind_hotkey(hwnd, action, *key))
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
        WM_HSCROLL => mutate(|app| {
            if lparam.0 == app.toolbar.slider.0 as isize {
                app.preview_opacity();
            }
        }),
        MORE_MENU => more_menu(hwnd),
        BOOKMARK_MENU => library::bookmark_menu(hwnd),
        basic_auth::PROMPT => basic_auth::dispatch(hwnd),
        userscripts::XHR_STEP => userscripts::dispatch_http(hwnd),
        MANAGER_REPLY => manager::dispatch_replies(),
        INSTANCE_UPDATE => mutate(|app| instances::apply(app)),
        SCRIPTS_CHANGED => mutate(|app| app.refresh_user_scripts()),
        WM_TIMER if instances::timer(hwnd, wparam.0) => {}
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
        OPEN_PANEL if wparam.0 == SETTINGS => manager::open_browser_settings(),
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
        ZOOM_FOCUS_CHANGED => mutate(|app| app.zoom_focus_changed()),
        TAB_MODE_READY => mutate(|app| app.finish_mode(wparam.0, lparam.0)),
        TAB_PAGE_ZOOM => mutate(|app| app.refresh_zoom(wparam.0, lparam.0 != 0)),
        TAB_NATIVE_ZOOM => mutate(|app| app.native_zoom_changed(wparam.0)),
        WM_COMMAND => {
            if wparam.0 >> 16 == 0 {
                mutate(|app| app.action(wparam.0 & 0xffff));
            } else if wparam.0 & 0xffff == ZOOM_INPUT && wparam.0 >> 16 == EN_KILLFOCUS as usize {
                let _ = PostMessageW(Some(hwnd), ZOOM_FOCUS_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
        ACTION | WM_HOTKEY => mutate(|app| app.action(wparam.0)),
        TAB_DETAILS => mutate(|app| {
            app.refresh_tab(wparam.0, false);
            instances::schedule(app.hwnd);
        }),
        TAB_POPUP => {
            let urls = POPUPS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
            mutate(|app| {
                for url in urls {
                    app.new_tab(url, false);
                }
            });
        }
        WM_SIZE => mutate(|app| {
            ui::shape(app.hwnd);
            app.layout();
            app.remember_bounds();
            instances::schedule(app.hwnd);
        }),
        WM_MOVE => mutate(|app| {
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

unsafe fn more_menu(hwnd: HWND) {
    let Some((button, pinned, clean, mobile, dark, proxy_enabled, proxy_pending)) =
        APP.with(|state| {
            state.borrow().as_ref().map(|app| {
                (
                    app.toolbar.more,
                    app.pinned,
                    app.clean,
                    app.preferences.mobile,
                    app.preferences.dark_theme,
                    app.preferences.proxy.enabled,
                    app.proxy_pending(),
                )
            })
        })
    else {
        return;
    };
    let mut area = RECT::default();
    let _ = GetWindowRect(button, &mut area);
    let Ok(menu) = CreatePopupMenu() else { return };
    for (command, label, checked) in [
        (BOOKMARKS, w!("收藏夹"), false),
        (HISTORY, w!("历史记录"), false),
        (GROUP_MANAGER, w!("App 组管理"), false),
        (PIN, w!("窗口置顶"), pinned),
        (CLEAN, w!("极简模式  Ctrl+Shift+B"), clean),
        (OPACITY, w!("窗口不透明度"), false),
        (REOPEN, w!("重新打开关闭的标签页  Ctrl+Shift+T"), false),
        (ZOOM, w!("缩放"), false),
        (MOBILE, w!("手机模式"), mobile),
        (DARK_THEME, w!("暗色模式"), dark),
    ] {
        let flags = if checked {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(menu, flags, command, label);
    }
    if let Ok(proxy_menu) = CreatePopupMenu() {
        let flags = MF_STRING
            | if proxy_enabled {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
        let _ = AppendMenuW(proxy_menu, flags, PROXY_TOGGLE, w!("启用代理"));
        let _ = AppendMenuW(proxy_menu, MF_STRING, SETTINGS, w!("代理设置"));
        let _ = AppendMenuW(
            proxy_menu,
            MF_STRING,
            PROXY_RESTART,
            w!("重启实例（使代理生效）"),
        );
        let label = if proxy_pending {
            w!("代理（等待重启）")
        } else {
            w!("代理")
        };
        if AppendMenuW(menu, MF_POPUP, proxy_menu.0 as usize, label).is_err() {
            let _ = DestroyMenu(proxy_menu);
        }
    }
    let _ = AppendMenuW(menu, MF_STRING, SETTINGS, w!("设置  Ctrl+Shift+,"));
    let selection = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_BOTTOMALIGN,
        area.left,
        area.top,
        Some(0),
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
    if selection.0 != 0 {
        mutate(|app| app.action(selection.0 as usize));
    }
}

impl App {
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
            SHOW_INSTANCE => self.show(),
            BOOKMARKS => {
                let _ = PostMessageW(Some(self.hwnd), BOOKMARK_MENU, WPARAM(0), LPARAM(0));
            }
            BOOKMARK_MANAGER | HISTORY | SETTINGS | SCRIPT_SETTINGS | GROUP_MANAGER
            | AD_SETTINGS => {
                let _ = PostMessageW(Some(self.hwnd), OPEN_PANEL, WPARAM(action), LPARAM(0));
            }
            ADD_BOOKMARK => self.bookmark_current(),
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
                } else if !self.clean {
                    self.opacity_preview = None;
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
                if self.visible && !IsIconic(self.hwnd).as_bool() {
                    self.hide(action == BOSS);
                } else {
                    self.show();
                }
            }
            HIDE => self.hide(false),
            MORE => {
                let _ = PostMessageW(Some(self.hwnd), MORE_MENU, WPARAM(0), LPARAM(0));
            }
            CLEAN => {
                self.clean = !self.clean;
                self.opacity_preview = None;
                self.zoom_open = false;
                self.address_focus = false;
                self.layout();
                self.restore_focus();
            }
            PIN => {
                self.pinned = !self.pinned;
                self.sync_topmost();
            }
            OPACITY => {
                self.zoom_open = false;
                if self.opacity_preview.is_some() {
                    self.opacity_preview = None;
                    self.layout();
                } else {
                    self.opacity_preview = Some(self.opacity);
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
            END_PREVIEW if self.opacity_preview.take().is_some() => {
                self.layout();
                let _ = SetFocus(Some(self.toolbar.opacity));
            }
            _ => self.browser_action(action),
        }
    }

    fn update_preferences(
        &mut self,
        apply: impl FnOnce(&mut preferences::Preferences),
    ) -> std::io::Result<()> {
        let updated = preferences::Preferences::update(&self.data_root, apply)?;
        unsafe { self.change_preferences(updated) };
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

    unsafe fn zoom_focus_changed(&mut self) {
        if self.zoom_open && !self.toolbar.zoom_has_focus(GetFocus()) {
            if let Some(factor) = self
                .zoom_input_value()
                .filter(|factor| *factor != self.page_zoom())
            {
                self.set_page_zoom(factor);
            }
            self.zoom_open = false;
            self.layout();
        }
    }

    unsafe fn hide(&mut self, boss: bool) {
        basic_auth::cancel(self.hwnd);
        if self.visible {
            self.address_focus = GetFocus() == self.toolbar.address;
        }
        let _ = EndMenu();
        let _ = ReleaseCapture();
        self.opacity_preview = None;
        self.visible = false;
        instances::schedule(self.hwnd);
        self.boss_hidden = boss;
        if boss {
            self.mute_tabs(true);
        }
        self.layout();
        let _ = ShowWindow(self.hwnd, SW_HIDE);
    }

    unsafe fn show(&mut self) {
        self.visible = true;
        instances::schedule(self.hwnd);
        self.boss_hidden = false;
        let _ = ShowWindow(
            self.hwnd,
            if self.locked {
                SW_SHOWNOACTIVATE
            } else {
                SW_RESTORE
            },
        );
        self.layout();
        self.mute_tabs(false);
        if !self.locked {
            let _ = SetForegroundWindow(self.hwnd);
            self.restore_focus();
        }
    }

    unsafe fn toggle_lock(&mut self) {
        self.locked = !self.locked;
        if self.locked {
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
        self.apply_opacity();
        self.opacity_preview = None;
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

    unsafe fn preview_opacity(&mut self) {
        let Some(previous) = self.opacity_preview else {
            return;
        };
        let value = SendMessageW(self.toolbar.slider, TBM_GETPOS, None, None)
            .0
            .clamp(0, 100) as u8;
        self.opacity = if value == 0 { previous } else { value };
        self.apply_opacity();
        let _ = SetWindowTextW(
            self.toolbar.opacity,
            &HSTRING::from(format!("{}%", self.opacity)),
        );
        let _ = InvalidateRect(Some(self.toolbar.opacity), None, false);
        if value == 0 {
            self.hide(false);
        }
    }

    unsafe fn apply_opacity(&self) {
        if let Err(error) = SetLayeredWindowAttributes(
            self.hwnd,
            COLORREF(0),
            window_alpha(self.opacity),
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
        self.saved.opacity = self.opacity;
        self.saved.clean = self.clean;
        self.saved.bounds = self.normal_bounds.or(self.saved.bounds);
        self.store.save(&self.saved)
    }

    unsafe fn shutdown(&mut self) {
        basic_auth::cancel(self.hwnd);
        instances::remove(&self.data_root);
        let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray);
        if let Some(icon) = self.custom_icon.take() {
            let _ = DestroyIcon(icon);
        }
        let _ = UnregisterHotKey(Some(self.hwnd), BOSS as i32);
        let _ = UnregisterHotKey(Some(self.hwnd), LOCK as i32);
        for tab in self.tabs.drain(..) {
            tab.close();
        }
    }
}

fn window_alpha(opacity: u8) -> u8 {
    ((u16::from(opacity) * 255 + 50) / 100) as u8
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
    let _ = MessageBoxW(
        Some(hwnd),
        &HSTRING::from(error.to_string()),
        TITLE,
        MB_ICONERROR,
    );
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
        (true, false, _, 0x4c) => Some(ADDRESS),
        (true, false, true, 0x42) => Some(CLEAN),
        (true, false, false, 0x46) => Some(FIND),
        (true, false, true, 0x4f) => Some(BOOKMARK_MANAGER),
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
