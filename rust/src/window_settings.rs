use super::*;
use std::{
    io,
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::core::BOOL;
use windows::Win32::Graphics::Dwm::DwmFlush;

pub(super) const HOTKEY_DEFAULTS: [&str; 2] = ["Alt+X", "Ctrl+Alt+L"];
pub(super) const VISIBILITY_TIMER: usize = 93;
pub(super) const VISIBILITY_FRAME: u32 = WM_APP + 27;
const VISIBILITY_TIMEOUT_MS: u32 = 320;

pub(super) struct VisibilityFade {
    id: u32,
    pub level: u8,
    from: u8,
    target: u8,
    started: Instant,
    duration: Duration,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
}

impl VisibilityFade {
    fn new(id: u32, from: u8, target: u8, started: Instant) -> Self {
        Self {
            id,
            level: from,
            from,
            target,
            started,
            duration: visibility_duration(from, target),
            deadline: started + Duration::from_millis(u64::from(VISIBILITY_TIMEOUT_MS)),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn level_at(&self, now: Instant) -> u8 {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= self.duration {
            return self.target;
        }

        let progress = elapsed.as_secs_f64() / self.duration.as_secs_f64();
        let progress = if self.target > self.from {
            cubic_bezier(progress, 0.25, 0.1, 0.25, 1.0)
        } else {
            cubic_bezier(progress, 0.42, 0.0, 0.58, 1.0)
        };
        (f64::from(self.from) + (f64::from(self.target) - f64::from(self.from)) * progress)
            .round()
            .clamp(0.0, 255.0) as u8
    }

    fn frame_level(&self, id: u32, now: Instant) -> Option<u8> {
        (self.id == id).then(|| self.level_at(now))
    }
}

fn visibility_duration(from: u8, target: u8) -> Duration {
    let full_duration = if target > from { 155_000.0 } else { 125_000.0 };
    Duration::from_micros(
        (full_duration * f64::from(from.abs_diff(target)) / f64::from(u8::MAX)).round() as u64,
    )
    .max(Duration::from_millis(65))
}

fn cubic_bezier(progress: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let mut lower = 0.0;
    let mut upper = 1.0;
    for _ in 0..14 {
        let t = (lower + upper) / 2.0;
        if cubic_coordinate(t, x1, x2) < progress {
            lower = t;
        } else {
            upper = t;
        }
    }
    cubic_coordinate((lower + upper) / 2.0, y1, y2)
}

fn cubic_coordinate(t: f64, first: f64, second: f64) -> f64 {
    3.0 * (1.0 - t).powi(2) * t * first + 3.0 * (1.0 - t) * t.powi(2) * second + t.powi(3)
}

fn start_visibility_frames(
    hwnd: HWND,
    id: u32,
    started: Instant,
    duration: Duration,
    cancelled: Arc<AtomicBool>,
) -> io::Result<()> {
    let hwnd = hwnd.0 as usize;
    thread::Builder::new()
        .name("visibility-fade".into())
        .spawn(move || {
            while !cancelled.load(Ordering::Relaxed) && started.elapsed() < duration {
                let frame_started = Instant::now();
                let _ = unsafe { DwmFlush() };
                if !cancelled.load(Ordering::Relaxed) {
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(hwnd as *mut _)),
                            VISIBILITY_FRAME,
                            WPARAM(id as usize),
                            LPARAM(0),
                        )
                    };
                    // DwmFlush can return immediately when composition has no pending work.
                    // Keep the helper thread close to a display-frame cadence in that case.
                    thread::sleep(Duration::from_millis(8).saturating_sub(frame_started.elapsed()));
                }
            }
            if !cancelled.load(Ordering::Relaxed) {
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(hwnd as *mut _)),
                        VISIBILITY_FRAME,
                        WPARAM(id as usize),
                        LPARAM(0),
                    )
                };
            }
        })?;
    Ok(())
}

pub(super) struct OpacityPreview {
    value: u8,
    edited: bool,
}

#[derive(Clone, Copy)]
pub(super) struct WindowOptions {
    size: (i32, i32),
    pinned: bool,
    clean: bool,
}

impl OpacityPreview {
    pub(super) fn new(value: u8) -> Self {
        Self {
            value,
            edited: false,
        }
    }
}

#[derive(Debug)]
pub(super) struct HotkeyError {
    pub field: &'static str,
    message: &'static str,
}

impl std::fmt::Display for HotkeyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message)
    }
}

impl std::error::Error for HotkeyError {}

fn hotkey_error(field: &'static str, message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, HotkeyError { field, message })
}

fn requested_hotkey(
    value: &str,
    allow_empty: bool,
    field: &'static str,
) -> io::Result<Option<Hotkey>> {
    if allow_empty && value.trim().is_empty() {
        return Ok(None);
    }
    Hotkey::parse(value)
        .map(Some)
        .ok_or_else(|| hotkey_error(field, "请输入有效的快捷键，例如 F9 或 Ctrl+Shift+F9"))
}

pub(super) fn configured_hotkeys(prefs: &preferences::Preferences) -> [Option<Hotkey>; 2] {
    [
        prefs
            .boss_enabled
            .then(|| Hotkey::parse(&prefs.boss_hotkey))
            .flatten(),
        Hotkey::parse(&prefs.lock_hotkey),
    ]
}

impl App {
    pub(super) unsafe fn apply_hotkeys(
        &mut self,
        boss: Option<Hotkey>,
        lock: Option<Hotkey>,
    ) -> io::Result<()> {
        let current = [self.boss_key, self.lock_key];
        let desired = [boss, lock];
        self.register_new_hotkeys(current, desired)?;
        self.release_removed_hotkeys(current, desired);
        [self.boss_key, self.lock_key] = desired;
        Ok(())
    }

    unsafe fn register_new_hotkeys(
        &self,
        current: [Option<Hotkey>; 2],
        desired: [Option<Hotkey>; 2],
    ) -> io::Result<()> {
        let [boss, lock] = desired;
        if boss.is_some() && boss == lock {
            return Err(hotkey_error("both", "两个快捷键不能使用同一组合键"));
        }
        let mut registered = Vec::new();
        for (field, key) in ["boss", "lock"].into_iter().zip(desired) {
            let Some(key) = key.filter(|key| !current.contains(&Some(*key))) else {
                continue;
            };
            if !bind_hotkey(self.hwnd, key) {
                for key in registered {
                    unbind_hotkey(self.hwnd, key);
                }
                return Err(hotkey_error(field, "快捷键已被占用，已保留原快捷键"));
            }
            registered.push(key);
        }
        Ok(())
    }

    unsafe fn release_removed_hotkeys(
        &mut self,
        from: [Option<Hotkey>; 2],
        keep: [Option<Hotkey>; 2],
    ) {
        for key in from
            .into_iter()
            .flatten()
            .filter(|key| !keep.contains(&Some(*key)))
        {
            if let Some(slot) = self
                .unregistered_hotkeys
                .iter_mut()
                .find(|slot| **slot == Some(key))
            {
                *slot = None;
            } else {
                unbind_hotkey(self.hwnd, key);
            }
        }
    }

    pub(super) unsafe fn save_settings(
        &mut self,
        window: Option<&Value>,
        hotkeys: Option<&Value>,
        update: impl FnOnce(&mut preferences::Preferences) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.group_switch {
            return Err(preferences::invalid("App 组正在切换，请稍后重试"));
        }
        self.end_hotkey_capture(None, None);
        let previous_window = self.window_options();
        let new_window = window.map(|args| self.read_window_options(previous_window, args));
        let mut touched_window = false;
        let mut saved_window = false;
        let current = [self.boss_key, self.lock_key];
        let mut requested = None;
        let root = self.data_root.clone();
        let updated = preferences::Preferences::update(&root, |prefs| {
            update(prefs)?;
            if let Some(args) = hotkeys {
                requested = Some(self.prepare_hotkeys(args, prefs, current)?);
            }
            if let Some(options) = new_window {
                touched_window = true;
                self.apply_window_options(options)?;
                self.save_session()?;
                saved_window = true;
            }
            Ok(())
        });
        match updated {
            Ok(updated) => {
                if let Some(desired) = requested {
                    self.release_removed_hotkeys(current, desired);
                    [self.boss_key, self.lock_key] = desired;
                }
                self.apply_preferences(updated);
                Ok(())
            }
            Err(error) => {
                if let Some(desired) = requested {
                    self.release_removed_hotkeys(desired, current);
                }
                if touched_window {
                    let rollback = self.apply_window_options(previous_window).and_then(|()| {
                        if saved_window {
                            self.save_session()
                        } else {
                            Ok(())
                        }
                    });
                    if let Err(rollback) = rollback {
                        return Err(io::Error::other(format!(
                            "{error}\n恢复窗口设置失败：{rollback}"
                        )));
                    }
                }
                Err(error)
            }
        }
    }

    unsafe fn prepare_hotkeys(
        &self,
        args: &Value,
        prefs: &mut preferences::Preferences,
        current: [Option<Hotkey>; 2],
    ) -> io::Result<[Option<Hotkey>; 2]> {
        let enabled = args["enabled"].as_bool().unwrap_or(prefs.boss_enabled);
        let boss = requested_hotkey(
            args["boss"].as_str().unwrap_or(&prefs.boss_hotkey),
            !enabled,
            "boss",
        )?;
        let lock = requested_hotkey(
            args["lock"].as_str().unwrap_or(&prefs.lock_hotkey),
            true,
            "lock",
        )?;
        let configured_boss = enabled.then_some(boss).flatten();
        if configured_boss.is_some() && configured_boss == lock {
            return Err(hotkey_error("both", "两个快捷键不能使用同一组合键"));
        }
        let old = configured_hotkeys(prefs);
        let configured = [configured_boss, lock];
        let overrides = [self.boss_override.is_some(), self.lock_override.is_some()];
        let desired = std::array::from_fn(|index| {
            if !overrides[index] && configured[index] != old[index] {
                configured[index]
            } else {
                current[index]
            }
        });
        self.register_new_hotkeys(current, desired)?;
        prefs.boss_enabled = enabled;
        prefs.boss_hotkey = boss
            .map(Hotkey::label)
            .unwrap_or_else(|| HOTKEY_DEFAULTS[0].into());
        prefs.lock_hotkey = lock.map(Hotkey::label).unwrap_or_default();
        if let Some(pause) = args["pause"].as_bool() {
            prefs.pause_on_boss = pause;
        }
        Ok(desired)
    }

    pub(super) unsafe fn sync_preferences(&mut self) {
        match preferences::Preferences::changed(&self.data_root, &mut self.preferences_snapshot) {
            Ok(Some(updated)) => self.apply_shared_preferences(updated),
            Ok(None) if self.retry_hotkeys() => manager::hotkeys_changed(self),
            Ok(None) => {}
            Err(error) => {
                diagnostics::write(format_args!("Could not reload browser settings: {error}"))
            }
        }
    }

    unsafe fn apply_shared_preferences(&mut self, updated: preferences::Preferences) {
        let mut shared = self.preferences.clone();
        shared.opacity = updated.opacity;
        shared.boss_enabled = updated.boss_enabled;
        shared.boss_hotkey = updated.boss_hotkey;
        shared.lock_hotkey = updated.lock_hotkey;
        shared.pause_on_boss = updated.pause_on_boss;
        shared.privacy = updated.privacy;
        shared.site_zooms = updated.site_zooms;
        shared.rounded = updated.rounded;
        shared.radius = updated.radius;
        shared.page_rounded = updated.page_rounded;
        self.apply_preferences(shared);
    }

    pub(super) unsafe fn apply_preferences(&mut self, updated: preferences::Preferences) {
        let old_keys = configured_hotkeys(&self.preferences);
        let keys = configured_hotkeys(&updated);
        let hotkeys_changed = updated.boss_enabled != self.preferences.boss_enabled
            || updated.boss_hotkey != self.preferences.boss_hotkey
            || updated.lock_hotkey != self.preferences.lock_hotkey
            || updated.pause_on_boss != self.preferences.pause_on_boss;
        let opacity = updated
            .opacity
            .filter(|_| updated.opacity != self.preferences.opacity);
        for (index, overridden) in [self.boss_override.is_some(), self.lock_override.is_some()]
            .into_iter()
            .enumerate()
        {
            self.pending_hotkeys[index] =
                !overridden && (self.pending_hotkeys[index] || keys[index] != old_keys[index]);
        }
        if let Some(opacity) = opacity {
            self.apply_saved_opacity(opacity);
        }
        let old_privacy = self.preferences.privacy.clone();
        self.change_preferences(updated);
        self.apply_privacy_settings(old_privacy, false);
        if self.retry_hotkeys() || hotkeys_changed {
            manager::hotkeys_changed(self);
        }
    }

    unsafe fn retry_hotkeys(&mut self) -> bool {
        if self.group_switch
            || self.active_hotkey_capture.is_some()
            || !self.pending_hotkeys.contains(&true)
        {
            return false;
        }
        let original = [self.boss_key, self.lock_key];
        let keys = configured_hotkeys(&self.preferences);
        let [boss, lock] = std::array::from_fn(|i| {
            if self.pending_hotkeys[i] {
                keys[i]
            } else {
                original[i]
            }
        });
        if self.apply_hotkeys(boss, lock).is_err() {
            // A conflict on one key need not block the other setting.
            let _ = self.apply_hotkeys(boss, self.lock_key);
            let _ = self.apply_hotkeys(self.boss_key, lock);
        }
        let actual = [self.boss_key, self.lock_key];
        for (index, pending) in self.pending_hotkeys.iter_mut().enumerate() {
            *pending &= actual[index] != keys[index];
        }
        original != actual
    }

    pub(super) unsafe fn is_window_covered(&self) -> bool {
        if GetForegroundWindow() == self.hwnd {
            return false;
        }
        let Ok(bounds) = ui::content_bounds(self.hwnd) else {
            return false;
        };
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

    pub(super) unsafe fn animations_enabled(&self) -> bool {
        let mut enabled = BOOL::default();
        self.preferences.animation
            && SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut enabled as *mut BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
            && enabled.as_bool()
    }

    pub(super) unsafe fn begin_visibility_fade(&mut self, target: u8) -> bool {
        let started = Instant::now();
        let from = self.visibility_fade.as_ref().map_or_else(
            || {
                if IsWindowVisible(self.hwnd).as_bool() {
                    u8::MAX
                } else {
                    0
                }
            },
            |fade| fade.level,
        );
        self.cancel_visibility_fade();
        if from == target
            || (self.privacy_locked && !self.privacy_screen_ready)
            || self.locked
            || self.displayed_opacity() == 0
            || IsIconic(self.hwnd).as_bool()
            || !self.animations_enabled()
        {
            return false;
        }
        if SetTimer(
            Some(self.hwnd),
            VISIBILITY_TIMER,
            VISIBILITY_TIMEOUT_MS,
            None,
        ) == 0
        {
            return false;
        }
        self.visibility_serial = self.visibility_serial.wrapping_add(1);
        let id = self.visibility_serial;
        let fade = VisibilityFade::new(id, from, target, started);
        let duration = fade.duration;
        let cancelled = fade.cancelled.clone();
        self.chrome.set_visible(true);
        self.visibility_fade = Some(fade);
        self.apply_opacity();
        if start_visibility_frames(self.hwnd, id, started, duration, cancelled).is_err() {
            self.cancel_visibility_fade();
            return false;
        }
        true
    }

    pub(super) unsafe fn visibility_frame(&mut self, id: u32) {
        let now = Instant::now();
        let Some(level) = self
            .visibility_fade
            .as_ref()
            .and_then(|fade| fade.frame_level(id, now))
        else {
            return;
        };

        let complete = if let Some(fade) = self.visibility_fade.as_mut() {
            fade.level = level;
            level == fade.target
        } else {
            false
        };
        if complete {
            self.finish_visibility_fade();
        } else {
            self.apply_opacity();
        }
    }

    pub(super) unsafe fn check_visibility_timeout(&mut self) {
        if self
            .visibility_fade
            .as_ref()
            .is_some_and(|fade| Instant::now() >= fade.deadline)
        {
            self.finish_visibility_fade();
        }
    }

    pub(super) unsafe fn cancel_visibility_fade(&mut self) {
        if let Some(fade) = self.visibility_fade.take() {
            fade.cancelled.store(true, Ordering::Relaxed);
        }
        let _ = KillTimer(Some(self.hwnd), VISIBILITY_TIMER);
    }

    pub(super) unsafe fn finish_visibility_fade(&mut self) {
        self.cancel_visibility_fade();
        if !self.visible {
            self.finish_hide();
        }
        self.apply_opacity();
        self.layout();
    }

    pub(super) fn displayed_opacity(&self) -> u8 {
        self.opacity_preview
            .as_ref()
            .map_or(self.opacity, |preview| preview.value)
    }

    pub(super) unsafe fn apply_saved_opacity(&mut self, opacity: u8) {
        self.opacity = opacity;
        self.opacity_override = None;
        if self
            .opacity_preview
            .as_ref()
            .is_some_and(|preview| !preview.edited)
        {
            self.opacity_preview = Some(OpacityPreview::new(opacity));
        }
        self.draw_opacity();
        manager::opacity_changed(opacity);
    }

    unsafe fn draw_opacity(&self) {
        self.apply_opacity();
        self.layout();
    }

    pub(super) unsafe fn preview_opacity(&mut self, value: u8, commit: bool) {
        let Some(preview) = &mut self.opacity_preview else {
            return;
        };
        if value == 0 {
            self.hide_immediately();
            return;
        }
        if preview.value != value {
            preview.value = value;
            preview.edited = true;
            self.draw_opacity();
        }
        if commit {
            self.commit_opacity_preview();
        }
    }

    pub(super) unsafe fn commit_opacity_preview(&mut self) {
        // Applying preferences can render the toolbar. Keep the slider visible and focused.
        let Some(preview) = &self.opacity_preview else {
            return;
        };
        let value = preview.value;
        if preview.edited && value != self.opacity {
            let saved = preferences::Preferences::update(&self.data_root, |prefs| {
                prefs.opacity = Some(value);
                Ok(())
            });
            match saved {
                Ok(prefs) => {
                    self.apply_shared_preferences(prefs);
                    if self.opacity != value {
                        self.apply_saved_opacity(value);
                    }
                }
                Err(error) => show_error(
                    self.hwnd,
                    &Error::new(E_FAIL, format!("保存窗口透明度失败：{error}")),
                ),
            }
        }
        self.opacity_preview = Some(OpacityPreview::new(self.opacity));
        self.draw_opacity();
    }

    pub(super) unsafe fn cancel_opacity_preview(&mut self) {
        if self.opacity_preview.take().is_some() {
            self.draw_opacity();
        }
    }

    fn window_options(&self) -> WindowOptions {
        let [left, top, right, bottom] = self.normal_bounds.unwrap_or([0, 0, 360, 640]);
        WindowOptions {
            size: (right - left, bottom - top),
            pinned: self.pinned,
            clean: self.clean,
        }
    }

    unsafe fn read_window_options(&self, current: WindowOptions, args: &Value) -> WindowOptions {
        let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
        let dimension = |key, existing, min, max, fallback| {
            args[key].as_str().map_or(existing, |value| {
                value
                    .trim()
                    .parse::<i32>()
                    .ok()
                    .filter(|value| (min..=max).contains(value))
                    .unwrap_or(fallback)
                    * dpi
                    / 96
            })
        };
        WindowOptions {
            size: (
                dimension("width", current.size.0, MIN_WIDTH, 3840, 360),
                dimension("height", current.size.1, MIN_HEIGHT, 3840, 640),
            ),
            pinned: args["pinned"].as_bool().unwrap_or(current.pinned),
            clean: args["clean"].as_bool().unwrap_or(current.clean),
        }
    }

    unsafe fn apply_window_options(&mut self, options: WindowOptions) -> io::Result<()> {
        if options.size != self.window_options().size {
            self.resize_window(None, options.size)
                .map_err(io::Error::other)?;
        }
        self.pinned = options.pinned;
        self.clean = options.clean;
        self.sync_mouse_hook();
        self.cancel_opacity_preview();
        self.zoom_open = false;
        self.sync_topmost();
        self.layout();
        Ok(())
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

    pub(super) unsafe fn resize_window(
        &mut self,
        position: Option<(i32, i32)>,
        size: (i32, i32),
    ) -> Result<()> {
        let (x, y) = position.unwrap_or_default();
        let dpi = position.map_or_else(
            || GetDpiForWindow(self.hwnd).max(96) as i32,
            |position| startup_screen(Some(position)).1,
        );
        let padding = ui::physical(ui::WINDOW_GUTTER, dpi);
        let flags = SWP_NOZORDER
            | SWP_NOACTIVATE
            | if position.is_none() {
                SWP_NOMOVE
            } else {
                SET_WINDOW_POS_FLAGS(0)
            };
        SetWindowPos(
            self.hwnd,
            None,
            x - padding,
            y - padding,
            size.0 + padding * 2,
            size.1 + padding * 2,
            flags,
        )?;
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
        } else if self.icon_override {
            if let Some(icon) = self.icon_path.as_ref() {
                command.arg("--icon").arg(icon);
            }
        }
        if let Some(opacity) = self.opacity_override {
            command.args(["--opacity", &opacity.to_string()]);
        }
        command.spawn()?;
        let _ = PostMessageW(Some(self.hwnd), chrome::EXIT_WINDOW, WPARAM(0), LPARAM(0));
        Ok(())
    }
}

#[cfg(test)]
mod visibility_tests {
    use super::*;

    #[test]
    fn reentrant_visibility_frame_is_replayed_after_app_update() {
        APP.with(|state| {
            let _update = state.borrow_mut();
            unsafe {
                window_proc(
                    HWND::default(),
                    VISIBILITY_FRAME,
                    WPARAM(7),
                    LPARAM(0),
                    0,
                    0,
                );
            }
        });
        let queued = DEFERRED_COMMANDS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].0, VISIBILITY_FRAME);
        assert_eq!(queued[0].1 .0, 7);
    }

    #[test]
    fn visibility_fade_uses_elapsed_time_and_existing_direction_durations() {
        let started = Instant::now();
        let show = VisibilityFade::new(1, 0, u8::MAX, started);
        assert_eq!(show.duration, Duration::from_millis(155));
        assert_eq!(show.level_at(started), 0);
        assert!(show.level_at(started + show.duration / 2) > 127);
        assert_eq!(show.level_at(started + show.duration), u8::MAX);

        let hide = VisibilityFade::new(2, u8::MAX, 0, started);
        assert_eq!(hide.duration, Duration::from_millis(125));
        assert_eq!(hide.level_at(started), u8::MAX);
        assert!((125..=130).contains(&hide.level_at(started + hide.duration / 2)));
        assert_eq!(hide.level_at(started + hide.duration), 0);
    }

    #[test]
    fn reversed_fade_starts_from_the_sampled_opacity_and_ignores_stale_ids() {
        let started = Instant::now();
        let previous = VisibilityFade::new(3, 0, u8::MAX, started);
        let reversed_at = started + Duration::from_millis(50);
        let current = previous.level_at(reversed_at);
        let reversed = VisibilityFade::new(4, current, 0, reversed_at);

        assert_eq!(reversed.level_at(reversed_at), current);
        assert_eq!(reversed.frame_level(3, reversed_at), None);
        assert_eq!(reversed.frame_level(4, reversed_at), Some(current));
        assert_eq!(visibility_duration(200, u8::MAX), Duration::from_millis(65));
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
