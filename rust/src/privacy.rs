use super::*;
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    io,
    path::Path,
    time::{Duration, SystemTime},
};
use subtle::ConstantTimeEq;
use windows::Win32::Security::Cryptography::{
    BCryptDeriveKeyPBKDF2, BCryptGenRandom, BCRYPT_HMAC_SHA256_ALG_HANDLE,
    BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};

const ITERATIONS: u64 = 200_000;
pub(super) const LIMIT: u8 = 5;
const ATTEMPTS: &str = "privacy-attempts.json";

thread_local! {
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static WIPING: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn locked() -> bool {
    LOCKED.get()
}

pub(super) fn wiping() -> bool {
    WIPING.get()
}

pub(super) fn set_locked(value: bool) {
    LOCKED.set(value);
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Credential {
    salt: [u8; 16],
    hash: [u8; 32],
    iterations: u64,
}

impl Credential {
    fn new(pin: &str) -> io::Result<Self> {
        check_format(pin)?;
        let mut salt = [0; 16];
        unsafe { BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
            .ok()
            .map_err(io::Error::other)?;
        Ok(Self {
            salt,
            hash: derive(pin, &salt, ITERATIONS)?,
            iterations: ITERATIONS,
        })
    }

    fn verify(&self, pin: &str) -> io::Result<bool> {
        check_format(pin)?;
        if !(ITERATIONS..=2_000_000).contains(&self.iterations) {
            return Err(invalid("隐私密码配置无效"));
        }
        let hash = derive(pin, &self.salt, self.iterations)?;
        Ok(bool::from(hash.ct_eq(&self.hash)))
    }
}

fn derive(pin: &str, salt: &[u8; 16], iterations: u64) -> io::Result<[u8; 32]> {
    let mut hash = [0; 32];
    unsafe {
        BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA256_ALG_HANDLE,
            Some(pin.as_bytes()),
            Some(salt),
            iterations,
            &mut hash,
            0,
        )
    }
    .ok()
    .map_err(io::Error::other)?;
    Ok(hash)
}

fn valid_pin(pin: &str) -> bool {
    pin.len() == 4 && pin.bytes().all(|digit| digit.is_ascii_digit())
}

fn check_format(pin: &str) -> io::Result<()> {
    if valid_pin(pin) {
        Ok(())
    } else {
        Err(invalid("请输入 4 位数字密码"))
    }
}

pub(super) fn expired(start: SystemTime, now: SystemTime, minutes: u8) -> bool {
    now.duration_since(start).map_or(true, |elapsed| {
        elapsed >= Duration::from_secs(u64::from(minutes) * 60)
    })
}

fn timeout_check_deferred(visibility_fade: bool, checking_before_show: bool) -> bool {
    visibility_fade && !checking_before_show
}

fn invalid(message: &str) -> io::Error {
    preferences::invalid(message)
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Settings {
    credential: Option<Credential>,
    pub(super) minutes: u8,
    pub(super) erase: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            credential: None,
            minutes: 5,
            erase: false,
        }
    }
}

impl Settings {
    pub(super) fn enabled(&self) -> bool {
        self.credential.is_some()
    }

    pub(super) fn public(&self) -> Value {
        serde_json::json!({"enabled": self.enabled(), "minutes": self.minutes, "erase": self.erase})
    }

    fn verify(&self, pin: &str) -> io::Result<bool> {
        self.credential
            .as_ref()
            .ok_or_else(|| invalid("隐私模式已关闭"))?
            .verify(pin)
    }

    pub(super) fn normalize(&mut self) {
        if !valid_minutes(self.minutes) {
            self.minutes = 5;
        }
    }
}

fn valid_minutes(minutes: u8) -> bool {
    matches!(minutes, 0 | 1 | 5 | 15 | 30)
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
struct Attempts {
    failed: u8,
    pending: bool,
}

impl Attempts {
    fn begin(&mut self) {
        self.pending = true;
    }

    fn recover(&mut self) -> bool {
        if self.pending {
            self.finish(false);
            true
        } else {
            false
        }
    }

    fn finish(&mut self, verified: bool) {
        self.pending = false;
        self.failed = if verified {
            0
        } else {
            self.failed.saturating_add(1).min(LIMIT)
        };
    }

    fn remaining(&self) -> u8 {
        LIMIT.saturating_sub(self.failed)
    }
}

fn transaction<T>(root: &Path, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    data::with_lock(&root.join("privacy-transaction"), f)
}

pub(super) fn remaining(root: &Path, settings: &Settings) -> io::Result<Option<u8>> {
    if !settings.enabled() || !settings.erase {
        return Ok(None);
    }
    transaction(root, || {
        let current = preferences::Preferences::load(root)?.privacy;
        if !current.enabled() || !current.erase {
            return Ok(None);
        }
        let path = root.join(ATTEMPTS);
        let mut attempts: Attempts = data::read_json(&path)?;
        if attempts.recover() {
            data::write_json(&path, &attempts)?;
        }
        Ok(Some(attempts.remaining()))
    })
}

pub(super) fn wipe_requested(root: &Path) -> io::Result<bool> {
    let settings = preferences::Preferences::load(root)?.privacy;
    if !settings.enabled() || !settings.erase {
        return Ok(false);
    }
    let mut attempts: Attempts = data::read_json(&root.join(ATTEMPTS))?;
    attempts.recover();
    Ok(attempts.remaining() == 0)
}

pub(super) enum Unlock {
    Accepted,
    Rejected(Option<u8>),
    Erase,
}

pub(super) fn unlock(root: &Path, pin: &str) -> io::Result<Unlock> {
    check_format(pin)?;
    transaction(root, || {
        let settings = preferences::Preferences::load(root)?.privacy;
        if !settings.enabled() {
            return Ok(Unlock::Accepted);
        }
        if !settings.erase {
            return Ok(if settings.verify(pin)? {
                Unlock::Accepted
            } else {
                Unlock::Rejected(None)
            });
        }
        let path = root.join(ATTEMPTS);
        let mut attempts: Attempts = data::read_json(&path)?;
        if attempts.recover() {
            data::write_json(&path, &attempts)?;
        }
        if attempts.remaining() == 0 {
            return Ok(Unlock::Erase);
        }
        attempts.begin();
        data::write_json(&path, &attempts)?;
        let verified = settings.verify(pin)?;
        attempts.finish(verified);
        data::write_json(&path, &attempts)?;
        Ok(if verified {
            Unlock::Accepted
        } else if attempts.remaining() == 0 {
            Unlock::Erase
        } else {
            Unlock::Rejected(Some(attempts.remaining()))
        })
    })
}

pub(super) fn update(root: &Path, operation: &str, args: &Value) -> io::Result<Settings> {
    let field = |name| args[name].as_str().unwrap_or_default();
    let new_credential = || {
        let pin = field("pin");
        if pin != field("confirmation") {
            return Err(invalid("两次输入的密码不一致"));
        }
        Credential::new(pin)
    };
    transaction(root, || {
        preferences::Preferences::update(root, |prefs| {
            let settings = &mut prefs.privacy;
            if settings.erase && settings.enabled() {
                let mut attempts: Attempts = data::read_json(&root.join(ATTEMPTS))?;
                attempts.recover();
                if attempts.remaining() == 0 {
                    return Err(invalid("隐私模式正在清除数据"));
                }
            }
            if matches!(
                operation,
                "privacy_change" | "privacy_disable" | "privacy_erase"
            ) && !settings.verify(field("current"))?
            {
                return Err(invalid("当前密码错误"));
            }
            match operation {
                "privacy_enable" if !settings.enabled() => {
                    settings.credential = Some(new_credential()?);
                    settings.erase = false;
                }
                "privacy_change" => settings.credential = Some(new_credential()?),
                "privacy_disable" => {
                    if settings.erase {
                        data::write_json(&root.join(ATTEMPTS), &Attempts::default())?;
                    }
                    settings.credential = None;
                    settings.erase = false;
                }
                "privacy_timeout" => {
                    settings.minutes = args["minutes"]
                        .as_u64()
                        .and_then(|value| u8::try_from(value).ok())
                        .filter(|value| valid_minutes(*value))
                        .ok_or_else(|| invalid("自动锁定时长无效"))?;
                }
                "privacy_erase" => {
                    let enable = args["enabled"]
                        .as_bool()
                        .ok_or_else(|| invalid("抹除模式设置无效"))?;
                    if enable != settings.erase {
                        if enable {
                            privacy_wipe::validate(root)?;
                        }
                        data::write_json(&root.join(ATTEMPTS), &Attempts::default())?;
                    }
                    settings.erase = enable;
                }
                _ => return Err(invalid("隐私模式操作无效")),
            }
            Ok(())
        })
        .map(|prefs| prefs.privacy)
    })
}
impl App {
    pub(super) unsafe fn apply_privacy_settings(&mut self, old: Settings, local: bool) {
        if old == self.preferences.privacy {
            return;
        }
        manager::privacy_changed(&self.preferences.privacy);
        if !self.preferences.privacy.enabled() {
            self.privacy_remaining = None;
            self.leave_privacy_lock();
        } else {
            if !old.enabled() {
                if local {
                    self.privacy_hidden_at = None;
                    self.privacy_last_clock = None;
                } else {
                    self.enter_privacy_lock();
                }
            }
            self.check_privacy_timeout();
            self.refresh_privacy_attempts();
        }
    }

    pub(super) unsafe fn check_privacy_timeout(&mut self) {
        self.check_privacy_timeout_inner(false);
    }

    pub(super) unsafe fn check_privacy_timeout_before_show(&mut self) {
        self.check_privacy_timeout_inner(true);
    }

    pub(super) fn privacy_timeout_due(&self, now: SystemTime) -> bool {
        let Some(start) = self.privacy_hidden_at else {
            return false;
        };
        !self.visible
            && !self.privacy_locked
            && self.preferences.privacy.enabled()
            && (now < self.privacy_last_clock.unwrap_or(start)
                || expired(start, now, self.preferences.privacy.minutes))
    }

    unsafe fn check_privacy_timeout_inner(&mut self, checking_before_show: bool) {
        let Some(start) = self.privacy_hidden_at else {
            return;
        };
        if self.visible
            || self.privacy_locked
            || !self.preferences.privacy.enabled()
            || timeout_check_deferred(self.visibility_fade.is_some(), checking_before_show)
        {
            return;
        }
        let now = SystemTime::now();
        let previous = self.privacy_last_clock.replace(now).unwrap_or(start);
        if now < previous || expired(start, now, self.preferences.privacy.minutes) {
            self.enter_privacy_lock();
        }
    }

    unsafe fn enter_privacy_lock(&mut self) {
        if self.privacy_locked {
            return;
        }
        self.privacy_locked = true;
        self.end_clean_drag();
        window_mouse::clear_external_click();
        self.privacy_epoch = self.privacy_epoch.wrapping_add(1);
        self.privacy_screen_ready = false;
        set_locked(true);
        self.privacy_feedback = None;
        self.set_privacy_webviews(true);
        self.mute_tabs(true);
        self.reset_find();
        self.find.open = false;
        self.find.term.clear();
        self.finish_more_close();
        self.more_open = false;
        self.bookmark_sheet = None;
        self.zoom_open = false;
        self.cancel_opacity_preview();
        self.clear_link_status();
        basic_auth::cancel(self.hwnd);
        navigation_history::invalidate();
        browser::dismiss_tab_menus();
        tray_menu::dismiss_for_privacy(self.hwnd);
        let _ = show_tray_notification(self.hwnd, "", "", NOTIFY_ICON_INFOTIP_FLAGS(0));
        let _ = EndMenu();
        let _ = ReleaseCapture();
        window_mouse::passthrough::set_browser_locked(false);
        self.sync_mouse_hook();
        window_mouse::passthrough::refresh_browser_at_cursor();
        self.layout();
        self.apply_opacity();
        instances::schedule(self.hwnd);
        manager::close_all();
        close_owned_popups(self.hwnd);
        if self.visible {
            self.restore_focus();
        }
    }

    unsafe fn leave_privacy_lock(&mut self) {
        if !self.privacy_locked {
            return;
        }
        self.privacy_locked = false;
        set_locked(false);
        self.privacy_feedback = None;
        self.reapply_page_color_scheme();
        self.set_privacy_webviews(false);
        window_mouse::passthrough::set_browser_locked(self.locked);
        self.sync_mouse_hook();
        if !self.boss_hidden || self.visible {
            self.mute_tabs(false);
        }
        self.address_focus = false;
        instances::schedule(self.hwnd);
        self.apply_opacity();
        self.layout();
        if self.visible && !self.locked {
            self.restore_focus();
        }
    }

    pub(super) unsafe fn refresh_privacy_attempts(&mut self) {
        if self.privacy_wiping || !self.privacy_locked {
            return;
        }
        if let Ok(count) = remaining(&self.data_root, &self.preferences.privacy) {
            if count != self.privacy_remaining {
                self.privacy_remaining = count;
                self.layout();
            }
            if count == Some(0) {
                self.start_privacy_wipe();
            }
        }
    }

    pub(super) unsafe fn unlock_privacy(&mut self, pin: &str) {
        if !self.privacy_locked || !self.visible || self.privacy_wiping {
            return;
        }
        match unlock(&self.data_root, pin) {
            Ok(Unlock::Accepted) => {
                self.privacy_remaining = None;
                self.leave_privacy_lock();
            }
            Ok(Unlock::Rejected(count)) => {
                self.privacy_remaining = count;
                self.privacy_error("密码错误，请重试");
            }
            Ok(Unlock::Erase) => {
                self.privacy_remaining = Some(0);
                self.start_privacy_wipe();
            }
            Err(_) => self.privacy_error("无法验证密码，请重试"),
        }
    }

    fn privacy_error(&mut self, message: &'static str) {
        let serial = self
            .privacy_feedback
            .map_or(1, |(id, _)| id.wrapping_add(1));
        self.privacy_feedback = Some((serial, message));
        unsafe { self.layout() };
    }

    pub(super) unsafe fn start_privacy_wipe(&mut self) {
        if self.privacy_wiping || !wipe_requested(&self.data_root).unwrap_or(false) {
            return;
        }
        self.enter_privacy_lock();
        const REPORT: &str = "隐私清理未完成，请查看清理报告后重新启动";
        if let Some(helper) = &mut self.privacy_helper {
            if !matches!(helper.try_wait(), Ok(None))
                && self
                    .privacy_feedback
                    .is_none_or(|(_, message)| message != REPORT)
            {
                self.privacy_error(REPORT);
            }
            return;
        }
        match privacy_wipe::spawn(&self.data_root) {
            Ok(helper) => {
                self.privacy_helper = Some(helper);
                self.privacy_error("正在清除数据");
            }
            Err(_) => {
                const ERROR: &str = "无法启动隐私清理，请检查数据目录";
                if self
                    .privacy_feedback
                    .is_none_or(|(_, message)| message != ERROR)
                {
                    self.privacy_error(ERROR);
                }
            }
        }
    }
    fn begin_privacy_wipe_shutdown(&mut self) {
        self.privacy_wiping = true;
        WIPING.set(true);
        diagnostics::stop();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), preferences::TIMER);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub(super) unsafe fn exit_for_privacy_wipe(&mut self) {
        if !self.privacy_wiping && !wipe_requested(&self.data_root).unwrap_or(false) {
            return;
        }
        self.enter_privacy_lock();
        self.begin_privacy_wipe_shutdown();
        let _ = PostMessageW(Some(self.hwnd), chrome::EXIT_WINDOW, WPARAM(0), LPARAM(0));
    }
}

unsafe fn close_owned_popups(owner: HWND) {
    unsafe extern "system" fn close(hwnd: HWND, owner: LPARAM) -> windows::core::BOOL {
        let owner = HWND(owner.0 as *mut _);
        if hwnd != owner
            && GetAncestor(hwnd, GA_ROOTOWNER) == owner
            && IsWindowVisible(hwnd).as_bool()
        {
            let _ = PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0));
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        true.into()
    }
    let _ = EnumWindows(Some(close), LPARAM(owner.0 as isize));
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pin_requires_four_ascii_digits() {
        assert!(valid_pin("0123"));
        for pin in ["", "123", "12345", "１２３４", "12 4", "123\n"] {
            assert!(!valid_pin(pin));
        }
    }

    #[test]
    fn pin_hash_round_trip_uses_distinct_salts() {
        let first = Credential::new("0123").unwrap();
        let second = Credential::new("0123").unwrap();
        assert_ne!(first.salt, second.salt);
        assert!(first.verify("0123").unwrap());
        assert!(!first.verify("0124").unwrap());
        assert!(first.iterations >= 200_000);
    }

    #[test]
    fn pending_attempt_recovers_once_and_success_clears_failures() {
        let mut attempts = Attempts::default();
        for count in 1..=5 {
            attempts.begin();
            assert!(attempts.recover());
            assert!(!attempts.recover());
            assert_eq!(attempts.failed, count);
        }
        attempts.finish(true);
        assert_eq!(attempts, Attempts::default());
    }

    #[test]
    fn timeout_includes_elapsed_wall_time_and_rollback() {
        let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        assert!(!expired(start, start + Duration::from_secs(59), 1));
        assert!(expired(start, start + Duration::from_secs(60), 1));
        assert!(expired(start, start - Duration::from_secs(1), 30));
        assert!(expired(start, start, 0));
    }

    #[test]
    fn timeout_is_deferred_during_hide_fade_but_checked_when_show_interrupts() {
        assert!(timeout_check_deferred(true, false));
        assert!(!timeout_check_deferred(true, true));
        assert!(!timeout_check_deferred(false, false));
    }
}
