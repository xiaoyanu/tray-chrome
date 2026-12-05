use super::*;
use std::{io, path::Path, process::Command};
use windows::core::BOOL;

pub(super) const HOTKEY_DEFAULTS: [&str; 2] = ["Alt+X", "Ctrl+Alt+L"];

fn requested_hotkey(value: &str, allow_empty: bool) -> io::Result<Option<Hotkey>> {
    if allow_empty && value.trim().is_empty() {
        return Ok(None);
    }
    Hotkey::parse(value)
        .map(Some)
        .ok_or_else(|| preferences::invalid("请输入有效的组合键，例如 Ctrl+Shift+F9"))
}

impl App {
    unsafe fn apply_hotkeys(
        &mut self,
        boss: Option<Hotkey>,
        lock: Option<Hotkey>,
    ) -> io::Result<()> {
        if boss.is_some() && boss == lock {
            return Err(preferences::invalid("两个快捷键不能使用同一组合键"));
        }
        let changes = [(BOSS, self.boss_key, boss), (LOCK, self.lock_key, lock)]
            .into_iter()
            .filter(|(_, old, new)| old != new)
            .collect::<Vec<_>>();
        for &(action, old, _) in &changes {
            if old.is_some() {
                let _ = UnregisterHotKey(Some(self.hwnd), action as i32);
            }
        }
        let mut registered = Vec::new();
        for &(action, _, new) in &changes {
            if let Some(key) = new {
                if !bind_hotkey(self.hwnd, action, key) {
                    for action in registered {
                        let _ = UnregisterHotKey(Some(self.hwnd), action as i32);
                    }
                    for &(action, old, _) in &changes {
                        if let Some(old) = old {
                            let _ = bind_hotkey(self.hwnd, action, old);
                        }
                    }
                    return Err(preferences::invalid("快捷键已被占用，已保留原快捷键"));
                }
                registered.push(action);
            }
        }
        self.boss_key = boss;
        self.lock_key = lock;
        Ok(())
    }

    pub(super) unsafe fn save_hotkeys(&mut self, args: &Value) -> io::Result<()> {
        if self.group_switch {
            return Err(preferences::invalid("App 组正在切换，请稍后重试"));
        }
        let enabled = args["enabled"]
            .as_bool()
            .unwrap_or(self.preferences.boss_enabled);
        let pause = args["pause"]
            .as_bool()
            .unwrap_or(self.preferences.pause_on_boss);
        let boss = requested_hotkey(
            args["boss"]
                .as_str()
                .unwrap_or(&self.preferences.boss_hotkey),
            !enabled,
        )?;
        let lock = requested_hotkey(
            args["lock"]
                .as_str()
                .unwrap_or(&self.preferences.lock_hotkey),
            true,
        )?;
        let configured_boss = enabled.then_some(boss).flatten();
        if configured_boss.is_some() && configured_boss == lock {
            return Err(preferences::invalid("两个快捷键不能使用同一组合键"));
        }
        let old = (self.boss_key, self.lock_key);
        let boss_unchanged = enabled == self.preferences.boss_enabled
            && boss == Hotkey::parse(&self.preferences.boss_hotkey);
        let lock_unchanged = lock == Hotkey::parse(&self.preferences.lock_hotkey);
        let next_boss = if self.boss_override.is_some() || boss_unchanged {
            old.0
        } else {
            configured_boss
        };
        let next_lock = if self.lock_override.is_some() || lock_unchanged {
            old.1
        } else {
            lock
        };
        self.apply_hotkeys(next_boss, next_lock)?;
        let saved = self.update_preferences(|prefs| {
            prefs.boss_enabled = enabled;
            prefs.boss_hotkey = boss
                .map(Hotkey::label)
                .unwrap_or_else(|| HOTKEY_DEFAULTS[0].into());
            prefs.lock_hotkey = lock.map(Hotkey::label).unwrap_or_default();
            prefs.pause_on_boss = pause;
        });
        if saved.is_err() {
            let _ = self.apply_hotkeys(old.0, old.1);
        }
        saved
    }

    pub(super) unsafe fn is_window_covered(&self) -> bool {
        if GetForegroundWindow() == self.hwnd {
            return false;
        }
        let mut bounds = RECT::default();
        if GetWindowRect(self.hwnd, &mut bounds).is_err() {
            return false;
        }
        let mut other = self.hwnd;
        while let Ok(window) = GetWindow(other, GW_HWNDPREV) {
            other = window;
            if !IsWindowVisible(other).as_bool() || IsIconic(other).as_bool() {
                continue;
            }
            let mut owner = 0;
            GetWindowThreadProcessId(other, Some(&mut owner));
            let style = GetWindowLongPtrW(other, GWL_EXSTYLE);
            if owner == std::process::id()
                || style & (WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE).0 as isize != 0
            {
                continue;
            }
            let mut class = [0u16; 32];
            let length = GetClassNameW(other, &mut class).max(0) as usize;
            if matches!(
                String::from_utf16_lossy(&class[..length]).as_str(),
                "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
            ) {
                continue;
            }
            let mut overlap = RECT::default();
            let mut target = RECT::default();
            if GetWindowRect(other, &mut target).is_ok()
                && IntersectRect(&mut overlap, &bounds, &target).as_bool()
            {
                return true;
            }
        }
        false
    }

    pub(super) unsafe fn shape(&self) {
        ui::shape(
            self.hwnd,
            if self.preferences.rounded {
                self.preferences.radius
            } else {
                0
            },
        );
    }

    pub(super) unsafe fn show_animation(&self, hide: bool) -> bool {
        let mut enabled = BOOL::default();
        if !self.preferences.animation
            || self.locked
            || self.opacity_preview.is_some()
            || SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut enabled as *mut BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_err()
            || !enabled.as_bool()
        {
            return false;
        }
        let flags = if hide {
            AW_HIDE | AW_VER_POSITIVE
        } else {
            AW_ACTIVATE | AW_VER_NEGATIVE
        };
        AnimateWindow(self.hwnd, 150, AW_SLIDE | flags).is_ok()
    }

    pub(super) unsafe fn set_opacity(&mut self, value: u8) {
        if value == 0 {
            self.hide_immediately();
            return;
        }
        self.opacity = value.min(100);
        self.apply_opacity();
        let _ = SetWindowTextW(
            self.toolbar.opacity,
            &HSTRING::from(format!("{}%", self.opacity)),
        );
        let _ = InvalidateRect(Some(self.toolbar.opacity), None, false);
    }

    pub(super) unsafe fn save_window(&mut self, args: &Value) -> io::Result<()> {
        let dimension = |key, min, fallback| {
            args[key]
                .as_str()
                .and_then(|s: &str| s.trim().parse::<i32>().ok())
                .filter(|value| (min..=3840).contains(value))
                .unwrap_or(fallback)
        };
        let width = dimension("width", MIN_WIDTH, 360);
        let height = dimension("height", MIN_HEIGHT, 640);
        let animation = args["animation"]
            .as_bool()
            .unwrap_or(self.preferences.animation);
        self.update_preferences(|prefs| prefs.animation = animation)?;
        self.pinned = args["pinned"].as_bool().unwrap_or(self.pinned);
        self.clean = args["clean"].as_bool().unwrap_or(self.clean);
        self.sync_mouse_hook();
        self.opacity_preview = None;
        self.zoom_open = false;
        self.sync_topmost();
        let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
        self.resize_window(None, (width * dpi / 96, height * dpi / 96))
            .map_err(io::Error::other)?;
        self.save_session()
    }

    pub(super) unsafe fn reset_window(&mut self) -> io::Result<()> {
        let (area, dpi) = startup_screen(self.normal_bounds.map(|[x, y, _, _]| (x, y)));
        let size = (360 * dpi / 96, 640 * dpi / 96);
        let position = default_position(area, dpi, size);
        self.resize_window(Some(position), size)
            .map_err(io::Error::other)?;
        self.show();
        self.save_session()
    }

    unsafe fn resize_window(
        &mut self,
        position: Option<(i32, i32)>,
        size: (i32, i32),
    ) -> Result<()> {
        let (x, y) = position.unwrap_or_default();
        let flags = SWP_NOZORDER
            | SWP_NOACTIVATE
            | if position.is_none() {
                SWP_NOMOVE
            } else {
                SET_WINDOW_POS_FLAGS(0)
            };
        SetWindowPos(self.hwnd, None, x, y, size.0, size.1, flags)?;
        self.shape();
        self.layout();
        self.on_move();
        self.remember_bounds();
        instances::schedule(self.hwnd);
        Ok(())
    }

    pub(super) unsafe fn replace_icon(&mut self, path: PathBuf, icon: HICON) {
        SendMessageW(
            self.hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
        SendMessageW(
            self.hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
        self.tray.hIcon = icon;
        let _ = Shell_NotifyIconW(NIM_MODIFY, &self.tray);
        if let Some(previous) = self.custom_icon.replace(icon) {
            let _ = DestroyIcon(previous);
        }
        self.icon_path = Some(path);
        instances::schedule(self.hwnd);
    }

    pub(super) fn instance_command(&self) -> io::Result<Command> {
        let exe = std::env::current_exe()?;
        let mut command = Command::new(&exe);
        command
            .args(["--data-directory"])
            .arg(std::path::absolute(&self.data_root)?);
        if let Some(directory) = exe.parent() {
            command.current_dir(directory);
        }
        Ok(command)
    }

    pub(super) fn window_arguments(&self, command: &mut Command) {
        command.arg(if self.clean { "--clean" } else { "--unclean" });
        if let Some([left, top, right, bottom]) = self.normal_bounds {
            command.args(["--size", &format!("{}x{}", right - left, bottom - top)]);
        }
        if let Some(icon) = self.icon_path.as_ref() {
            command.arg("--icon").arg(icon);
        }
    }

    pub(super) unsafe fn restart_instance(&mut self) -> io::Result<()> {
        if self.group_switch || self.proxy_restart.is_some() {
            return Err(preferences::invalid("实例正在切换，请稍后重试"));
        }
        if self.proxy_pending() {
            self.begin_proxy_restart().map_err(io::Error::other)?;
            self.show();
            return Ok(());
        }
        self.save_session()?;
        let mut command = self.instance_command()?;
        command.args(["--open", "--restart-from", &std::process::id().to_string()]);
        append_hotkeys(&mut command, self.boss_override, self.lock_override);
        if self.session_lock.is_none() {
            self.window_arguments(&mut command);
            let mut tabs = self.tabs.iter().map(Tab::session_url);
            if let Some(first) = tabs.next() {
                command.args(["--url", &first]);
                for url in tabs {
                    command.args(["--tab", &url]);
                }
            }
            if let Some([left, top, _, _]) = self.normal_bounds {
                command.args(["--position", &format!("{left},{top}")]);
            }
            command.args(["--selected-tab", &self.active.to_string()]);
            command.args(["--opacity", &self.opacity.to_string()]);
        } else if self.icon_override {
            if let Some(icon) = self.icon_path.as_ref() {
                command.arg("--icon").arg(icon);
            }
        }
        command.spawn()?;
        self.shutdown();
        let _ = DestroyWindow(self.hwnd);
        Ok(())
    }
}

fn append_hotkeys(command: &mut Command, boss: Option<Option<Hotkey>>, lock: Option<Hotkey>) {
    match boss {
        Some(Some(key)) => {
            command.args(["--instance-hotkey", &key.label()]);
        }
        Some(None) => {
            command.arg("--no-instance-hotkey");
        }
        None => {}
    }
    if let Some(key) = lock {
        command.args(["--lock-hotkey", &key.label()]);
    }
}

pub(super) unsafe fn open_external(hwnd: HWND, url: &str) -> Result<()> {
    if !data::is_http_url(url) {
        return Err(Error::new(
            E_INVALIDARG,
            "仅支持在默认浏览器中打开 HTTP / HTTPS 网页",
        ));
    }
    if ShellExecuteW(
        Some(hwnd),
        w!("open"),
        &HSTRING::from(url),
        None,
        None,
        SW_SHOWNORMAL,
    )
    .0 as isize
        <= 32
    {
        return Err(Error::new(E_FAIL, "无法在默认浏览器中打开网址"));
    }
    Ok(())
}

pub(super) fn add_instance(app: &App) -> io::Result<()> {
    let mut command = app.instance_command()?;
    command
        .args(["--hidden", "--url", &app.preferences.home])
        .spawn()?;
    Ok(())
}

pub(super) fn create_page_shortcut(app: &App) -> io::Result<PathBuf> {
    let tab = app
        .tabs
        .get(app.active)
        .ok_or_else(|| preferences::invalid("网页尚未就绪"))?;
    let (url, title) = tab.page_details();
    if !data::is_http_url(&url) || url == preferences::START_PAGE {
        return Err(preferences::invalid(
            "仅支持为 HTTP / HTTPS 网页创建快捷方式",
        ));
    }
    let mut command = app.instance_command()?;
    command.args(["--url", &url, "--open"]);
    app.window_arguments(&mut command);
    let title = if title.trim().is_empty() {
        url::Url::parse(&url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or(url)
    } else {
        title
    };
    groups::create_desktop_link(command.get_program(), &title, command.get_args())
}

pub(super) fn save_icon_file(root: &Path, source: &Path) -> io::Result<PathBuf> {
    let handle = groups::load_icon(source)?;
    unsafe {
        let _ = DestroyIcon(handle);
    }
    let directory = std::path::absolute(root)?.join("custom-icons");
    std::fs::create_dir_all(&directory)?;
    let suffix = source.extension().and_then(|s| s.to_str()).unwrap_or("ico");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = directory.join(format!("{}-{stamp}.{suffix}", std::process::id()));
    std::fs::copy(source, &path)?;
    Ok(path)
}

pub(super) fn cropped_icon(root: &Path, encoded: &str) -> io::Result<PathBuf> {
    use windows::Win32::Security::Cryptography::{CryptStringToBinaryW, CRYPT_STRING_BASE64};
    if encoded.is_empty() || encoded.len() > 1400 * 1024 {
        return Err(preferences::invalid("裁剪图标数据无效"));
    }
    let encoded: Vec<_> = encoded.encode_utf16().collect();
    let mut bytes = vec![0; encoded.len()];
    let mut length = bytes.len() as u32;
    unsafe {
        CryptStringToBinaryW(
            &encoded,
            CRYPT_STRING_BASE64,
            Some(bytes.as_mut_ptr()),
            &mut length,
            None,
            None,
        )
        .map_err(io::Error::other)?;
    }
    bytes.truncate(length as usize);
    let icon = groups::png_icon(&bytes)?;
    unsafe {
        let _ = DestroyIcon(icon);
    }
    let directory = std::path::absolute(root)?.join("custom-icons");
    std::fs::create_dir_all(&directory)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = directory.join(format!("{}-{stamp}.png", std::process::id()));
    std::fs::write(&path, bytes)?;
    Ok(path)
}
