use super::{bookmarks, data, groups, history, preferences, state, userscripts, window_settings};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    core::HSTRING,
    Win32::Storage::FileSystem::{MoveFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ},
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct LegacySettings {
    zoom_factor: Option<f64>,
    bottom_toolbar_items: Option<Vec<String>>,
    home_page: Option<String>,
    #[serde(rename = "IsMobileUA")]
    is_mobile_ua: Option<bool>,
    window_width: Option<f64>,
    window_height: Option<f64>,
    window_left: Option<f64>,
    window_top: Option<f64>,
    is_dark_mode: bool,
    is_top_most: Option<bool>,
    is_super_minimal_mode: bool,
    is_animation_enabled: Option<bool>,
    window_opacity: Option<f64>,
    is_ad_block_enabled: bool,
    ad_block_rules: Option<Vec<String>>,
    ad_allow_rules: Option<Vec<String>>,
    is_proxy_enabled: bool,
    proxy_server: Option<String>,
    enable_rounded_corners: Option<bool>,
    corner_radius_px: Option<f64>,
    hotkey: Option<String>,
    window_lock_hotkey: Option<String>,
    #[serde(rename = "EnableGlobalHotKey")]
    enable_global_hotkey: Option<bool>,
    pause_media_on_hotkey_hide: bool,
}

impl LegacySettings {
    fn preferences(&self) -> io::Result<preferences::Preferences> {
        let mut prefs = preferences::Preferences::default();
        prefs.default_zoom = bounded(self.zoom_factor, 0.3, 3.0, prefs.default_zoom);
        prefs.home = self
            .home_page
            .as_deref()
            .map(preferences::homepage)
            .transpose()?
            .unwrap_or(prefs.home);
        prefs.mobile = self.is_mobile_ua.unwrap_or(prefs.mobile);
        prefs.dark_theme = self.is_dark_mode;
        prefs.animation = self.is_animation_enabled.unwrap_or(prefs.animation);
        prefs.rounded = self.enable_rounded_corners.unwrap_or(prefs.rounded);
        prefs.radius =
            bounded(self.corner_radius_px, 0.0, 200.0, f64::from(prefs.radius)).round() as u8;
        prefs.opacity = self
            .window_opacity
            .map(|value| (bounded(Some(value), 0.01, 1.0, 1.0) * 100.0).round() as u8);
        if let Some(address) = &self.proxy_server {
            let enabled = self.is_proxy_enabled && !address.trim().is_empty();
            let proxy = preferences::Proxy::parse(enabled, address);
            prefs.proxy = if enabled {
                proxy?
            } else {
                proxy.unwrap_or_default()
            };
        } else {
            prefs.proxy.enabled = self.is_proxy_enabled;
        }
        if let Some(items) = &self.bottom_toolbar_items {
            prefs.bottom_toolbar.clear();
            prefs.bottom_toolbar.extend(
                preferences::TOOLBAR_ITEMS
                    .iter()
                    .filter(|(name, _)| items.iter().any(|item| item == name))
                    .map(|(name, _)| (*name).to_owned()),
            );
        }
        prefs.adblock.enabled = self.is_ad_block_enabled;
        prefs.adblock.rules = self
            .ad_block_rules
            .clone()
            .filter(|rules| !rules.is_empty())
            .unwrap_or(prefs.adblock.rules);
        prefs.adblock.allow = self.ad_allow_rules.clone().unwrap_or_default();
        prefs.boss_enabled = self.enable_global_hotkey.unwrap_or(prefs.boss_enabled);
        prefs.pause_on_boss = self.pause_media_on_hotkey_hide;
        if let Some(hotkey) = self.hotkey.as_deref() {
            prefs.boss_hotkey = legacy_boss_key(hotkey);
        }
        if let Some(hotkey) = self.window_lock_hotkey.as_deref() {
            prefs.lock_hotkey = if hotkey.trim().is_empty() {
                String::new()
            } else {
                convert_hotkey(hotkey)?
            };
        }
        if prefs.boss_enabled && prefs.boss_hotkey == prefs.lock_hotkey {
            return Err(preferences::invalid(
                "旧版显示和锁定快捷键相同，请先在旧版调整设置。",
            ));
        }
        Ok(prefs)
    }

    fn session(&self) -> state::State {
        let position = self
            .window_left
            .zip(self.window_top)
            .and_then(legacy_position);
        let (work, dpi) = unsafe { super::startup_screen(position) };
        let physical = |dip: i32| dip.saturating_mul(dpi) / 96;
        let size = (
            physical(bounded(self.window_width, 200.0, 3840.0, 360.0).round() as i32)
                .clamp(super::MIN_WIDTH, 16384),
            physical(bounded(self.window_height, 150.0, 2160.0, 640.0).round() as i32)
                .clamp(super::MIN_HEIGHT, 16384),
        );
        let bounds = |left: i32, top: i32| {
            [
                left,
                top,
                left.saturating_add(size.0),
                top.saturating_add(size.1),
            ]
        };
        let bounds = position
            .map(|(left, top)| bounds(left, top))
            .filter(|rect| super::on_screen_bounds(*rect).is_some())
            .unwrap_or_else(|| {
                let (left, top) = super::default_position(work, dpi, size);
                bounds(left, top)
            });
        state::State {
            clean: self.is_super_minimal_mode,
            pinned: self.is_top_most.unwrap_or(true),
            bounds: Some(bounds),
            ..state::State::default()
        }
    }
}

fn legacy_position(dip: (f64, f64)) -> Option<(i32, i32)> {
    use super::{
        EnumDisplayMonitors, GetDpiForMonitor, HDC, HMONITOR, LPARAM, MDT_EFFECTIVE_DPI, RECT,
    };
    use windows::core::BOOL;

    struct Search {
        dip: (f64, f64),
        found: Option<(i32, i32)>,
    }

    unsafe extern "system" fn visit(
        monitor: HMONITOR,
        _: HDC,
        rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let search = &mut *(data.0 as *mut Search);
        let mut dpi_x = 96;
        let mut dpi_y = 96;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err() {
            return BOOL(1);
        }
        let pos = (
            (search.dip.0 * f64::from(dpi_x) / 96.0).round() as i32,
            (search.dip.1 * f64::from(dpi_y) / 96.0).round() as i32,
        );
        let rect = &*rect;
        if (rect.left..rect.right).contains(&pos.0)
            && (rect.top..rect.bottom).contains(&pos.1)
            && search.found.replace(pos).is_some()
        {
            // Old settings did not store a monitor ID to resolve overlapping DIP coordinates.
            search.found = None;
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut search = Search { dip, found: None };
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(visit),
            LPARAM((&mut search as *mut Search) as isize),
        );
    }
    search.found
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Catalog {
    active_file: String,
    files: Vec<PathBuf>,
}

fn bounded(value: Option<f64>, min: f64, max: f64, default: f64) -> f64 {
    value
        .filter(|value| (min..=max).contains(value))
        .unwrap_or(default)
}

fn legacy_boss_key(value: &str) -> String {
    let text = value.to_ascii_lowercase();
    let mut modifiers = super::HOT_KEY_MODIFIERS(0);
    for (name, flag) in [
        ("ctrl", super::MOD_CONTROL),
        ("control", super::MOD_CONTROL),
        ("alt", super::MOD_ALT),
        ("shift", super::MOD_SHIFT),
        ("win", super::MOD_WIN),
    ] {
        if text.contains(name) {
            modifiers |= flag;
        }
    }
    if modifiers.0 == 0 {
        modifiers = super::MOD_ALT;
    }
    // The C# show/hide hotkey used an A–Z key and fell back to X.
    let letter = text
        .rsplit(['+', ' '])
        .find(|part| !part.is_empty())
        .and_then(|part| match part.as_bytes() {
            [letter] if letter.is_ascii_lowercase() => Some(letter.to_ascii_uppercase()),
            _ => None,
        })
        .unwrap_or(b'X');
    super::Hotkey(modifiers, u32::from(letter)).label()
}

fn convert_hotkey(value: &str) -> io::Result<String> {
    super::Hotkey::parse(value)
        .map(|key| key.label())
        .ok_or_else(|| preferences::invalid("旧版包含无效的组合键，请先在旧版调整设置。"))
}

pub(super) fn import(source: &Path, target: &Path, profile: Option<&Path>) -> io::Result<()> {
    let source = fs::canonicalize(source)?;
    if !source.is_dir() {
        return Err(preferences::invalid("请选择旧版程序所在的目录。"));
    }
    if fs::symlink_metadata(target).is_ok() {
        return Err(preferences::invalid(
            "目标数据目录已存在，请用 --data-directory 指定新目录。",
        ));
    }
    let parent = target
        .parent()
        .ok_or_else(|| preferences::invalid("目标目录无效。"))?;
    let actual_parent = fs::canonicalize(parent).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("目标的上级目录不可用 {}：{error}", parent.display()),
        )
    })?;
    let profile = profile.map(fs::canonicalize).transpose()?;
    if actual_parent.starts_with(&source)
        || profile
            .as_ref()
            .is_some_and(|path| actual_parent.starts_with(path))
    {
        return Err(preferences::invalid("请把新数据目录放在旧版目录之外。"));
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = parent.join(format!(".traychrome-import-{}-{stamp}", std::process::id()));
    fs::create_dir(&stage)?;
    let result = import_to_stage(&source, &stage, target, profile.as_deref()).and_then(|()| {
        // Publish the prepared directory in one operation, without replacing a concurrent import.
        unsafe {
            MoveFileW(
                &HSTRING::from(stage.as_os_str()),
                &HSTRING::from(target.as_os_str()),
            )
        }
        .map_err(io::Error::other)
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

fn import_to_stage(
    source: &Path,
    stage: &Path,
    target: &Path,
    profile: Option<&Path>,
) -> io::Result<()> {
    if profile.is_none()
        && ![
            "settings.json",
            "site-zoom.json",
            "icon-settings.json",
            bookmarks::FILE_NAME,
            "history.json",
            "basic-auth.json",
            "app-groups.json",
            "apps.json",
            "userscripts",
        ]
        .iter()
        .any(|file| source.join(file).exists())
    {
        return Err(preferences::invalid(
            "这个目录没有找到可导入的 TrayChrome 数据。",
        ));
    }
    let mut prefs = preferences::Preferences::default();
    if let Some(settings) = read_optional::<LegacySettings>(&source.join("settings.json"))? {
        prefs = settings.preferences()?;
        state::Store::new(stage.into()).save(&settings.session())?;
    }
    if let Some(zooms) = read_optional::<BTreeMap<String, f64>>(&source.join("site-zoom.json"))? {
        for (host, factor) in zooms {
            let site = if host.parse::<std::net::Ipv6Addr>().is_ok() {
                preferences::site(&format!("http://[{host}]/"))
            } else {
                preferences::site(&format!("http://{host}/"))
                    .filter(|site| site.eq_ignore_ascii_case(&host))
            };
            if let Some(site) = site {
                if (0.3..=3.0).contains(&factor) {
                    prefs.site_zooms.insert(site, factor);
                }
            }
        }
    }
    if let Some(icon) = read_optional::<Value>(&source.join("icon-settings.json"))? {
        if let Some(path) = icon["IconPath"]
            .as_str()
            .filter(|path| !path.trim().is_empty())
        {
            prefs.icon = import_icon(source, stage, target, path)?;
        }
    }
    data::write_json(&stage.join(preferences::FILE_NAME), &prefs)?;
    for file in [bookmarks::FILE_NAME, "history.json", "basic-auth.json"] {
        copy_if_present(&source.join(file), &stage.join(file))?;
    }
    if stage.join(bookmarks::FILE_NAME).is_file() {
        bookmarks::handle(stage, "list", &Value::Null)?;
    }
    if stage.join("history.json").is_file() {
        history::handle(stage, "list", &Value::Null)?;
    }
    if let Some(auth) = read_optional::<Value>(&stage.join("basic-auth.json"))? {
        if !auth.is_array() {
            return Err(preferences::invalid("旧版 Basic Auth 文件格式不正确。"));
        }
    }
    import_scripts(source, stage)?;
    import_groups(source, stage, target)?;
    if let Some(profile) = profile {
        if !profile.join("EBWebView/Local State").is_file() {
            return Err(preferences::invalid(
                "请选择包含 EBWebView 的旧版 WebView2 用户数据目录。",
            ));
        }
        copy_profile(profile, &stage.join("WebView2"))?;
    }
    Ok(())
}

fn read_optional<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => data::parse_json(&bytes)
            .map(Some)
            .map_err(|error| io::Error::new(error.kind(), format!("{}：{error}", path.display()))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn copy_if_present(source: &Path, target: &Path) -> io::Result<()> {
    match fs::symlink_metadata(source) {
        Ok(metadata) if metadata.is_file() && !is_reparse_point(&metadata) => {
            fs::copy(source, target)?;
            Ok(())
        }
        Ok(_) => Err(preferences::invalid("迁移只接受普通文件。")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn import_icon(source: &Path, stage: &Path, target: &Path, path: &str) -> io::Result<String> {
    if path.starts_with("pack://") {
        if !preferences::ICONS
            .iter()
            .any(|(_, bundled)| *bundled == path)
        {
            return Err(preferences::invalid("旧版引用了未知的内置图标。"));
        }
        return Ok(path.into());
    }
    let saved = window_settings::save_icon_file(stage, &source.join(path))?;
    let relative = saved.strip_prefix(stage).map_err(io::Error::other)?;
    Ok(target.join(relative).to_string_lossy().into_owned())
}

fn import_scripts(source: &Path, stage: &Path) -> io::Result<()> {
    let source = source.join("userscripts");
    if !source.try_exists()? {
        return Ok(());
    }
    if is_reparse_point(&fs::symlink_metadata(&source)?) {
        return Err(preferences::invalid("请选择旧版实际的脚本目录。"));
    }
    let target = stage.join("userscripts");
    fs::create_dir(&target)?;
    fs::create_dir(target.join(".values"))?;
    copy_if_present(&source.join(".state.json"), &target.join(".state.json"))?;
    let values = source.join(".values");
    if values.try_exists()? && is_reparse_point(&fs::symlink_metadata(&values)?) {
        return Err(preferences::invalid("旧版脚本数据目录不能是链接。"));
    }
    for file in fs::read_dir(&source)? {
        let file = file?;
        let name = file.file_name();
        let Some(name) = name.to_str().filter(|name| userscripts::valid_id(name)) else {
            continue;
        };
        copy_if_present(&file.path(), &target.join(name))?;
        let name = format!("{name}.json");
        copy_if_present(&values.join(&name), &target.join(".values").join(&name))?;
    }
    userscripts::handle(stage, "list", &Value::Null)?;
    Ok(())
}

fn import_groups(source: &Path, stage: &Path, target: &Path) -> io::Result<()> {
    let catalog = read_optional::<Catalog>(&source.join("app-groups.json"))?;
    let catalog = match catalog {
        Some(catalog) => catalog,
        None if source.join("apps.json").is_file() => Catalog {
            active_file: "apps.json".into(),
            files: vec!["apps.json".into()],
        },
        None => return Ok(()),
    };
    let active = fs::canonicalize(source.join(catalog.active_file)).ok();
    let mut copied = Vec::new();
    for reference in catalog.files {
        let file = source.join(reference);
        let path = fs::canonicalize(&file).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("无法读取旧版 App 组 {}：{error}", file.display()),
            )
        })?;
        if copied.contains(&path) {
            continue;
        }
        let mut document: Value = data::parse_json(&fs::read(&path)?)?;
        let entries = document["Apps"]
            .as_array_mut()
            .ok_or_else(|| preferences::invalid("旧版 App 组文件缺少 Apps 列表。"))?;
        let base = path
            .parent()
            .ok_or_else(|| preferences::invalid("旧版 App 组目录无效。"))?;
        for entry in entries {
            if let Some(icon) = entry["IconPath"]
                .as_str()
                .filter(|icon| !icon.trim().is_empty())
            {
                entry["IconPath"] = json!(import_icon(base, stage, target, icon)?);
            }
        }
        let added = groups::handle(stage, "import", &json!({"document":document}))?;
        if active.as_ref() == Some(&path) {
            groups::handle(stage, "select", &json!({"id":added["id"]}))?;
        }
        copied.push(path);
    }
    Ok(())
}

fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

fn copy_profile(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir(target)?;
    for item in fs::read_dir(source)? {
        let item = item?;
        let path = item.path();
        let metadata = fs::symlink_metadata(&path)?;
        if is_reparse_point(&metadata) {
            return Err(preferences::invalid(
                "WebView2 数据目录包含链接，无法安全复制。",
            ));
        }
        let dest = target.join(item.file_name());
        if metadata.is_dir() {
            copy_profile(&path, &dest)?;
        } else {
            // Refuse to copy databases or other profile files held open for writing.
            let mut input = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .open(&path)
                .map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!(
                    "无法读取 WebView2 数据 {}。请先从托盘退出所有使用旧配置的窗口：{error}",
                    path.display()
                ),
                    )
                })?;
            io::copy(&mut input, &mut File::create(dest)?)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_the_effective_csharp_show_hide_hotkey() {
        assert_eq!(legacy_boss_key("X"), "Alt+X");
        assert_eq!(legacy_boss_key("Windows + A"), "Win+A");
        assert_eq!(legacy_boss_key("Ctrl + Alt + F9"), "Ctrl+Alt+X");
    }

    #[test]
    fn rejects_a_locked_profile_file_and_preserves_existing_target() {
        let root =
            std::env::temp_dir().join(format!("traychrome-migration-test-{}", std::process::id()));
        let source = root.join("legacy");
        let target = root.join("new");
        let profile = source.join("TrayChrome.exe.WebView2");
        fs::create_dir_all(profile.join("EBWebView")).unwrap();
        fs::write(source.join("settings.json"), b"{}").unwrap();
        let local_state = profile.join("EBWebView/Local State");
        let locked = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&local_state)
            .unwrap();
        assert!(import(&source, &target, Some(&profile)).is_err());
        assert!(!target.exists());
        assert!(fs::read_dir(&root).unwrap().count() == 1);
        drop(locked);

        import(&source, &target, Some(&profile)).unwrap();
        assert!(target.join("WebView2/EBWebView/Local State").is_file());
        let before = fs::read(target.join(preferences::FILE_NAME)).unwrap();
        fs::write(source.join("settings.json"), br#"{"IsDarkMode":true}"#).unwrap();
        assert!(import(&source, &target, None).is_err());
        assert_eq!(
            fs::read(target.join(preferences::FILE_NAME)).unwrap(),
            before
        );
        assert!(profile.join("EBWebView/Local State").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
