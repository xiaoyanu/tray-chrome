use crate::data::{is_http_url, read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    io::{self, ErrorKind, Read},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::Win32::{
    Graphics::GdiPlus::{
        GdipCreateBitmapFromScan0, GdipCreateBitmapFromStream, GdipCreateHICONFromBitmap,
        GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI, GdipGetImageGraphicsContext,
        GdipGraphicsClear, GdipSetInterpolationMode, GdiplusShutdown, GdiplusStartup,
        GdiplusStartupInput, InterpolationModeHighQualityBicubic, Status,
    },
    UI::{
        Shell::SHCreateMemStream,
        WindowsAndMessaging::{CreateIconFromResourceEx, DestroyIcon, HICON, LR_DEFAULTCOLOR},
    },
};

const DEFAULT_ICON: &str = "pack://application:,,,/Resources/Ampeross-Ampola-Chrome.ico";
const ICON_PACK_PREFIX: &str = "pack://application:,,,/Resources/";
const MAX_ICON_BYTES: u64 = 5 * 1024 * 1024;
const ICON_SIZE: i32 = 32;

#[derive(Deserialize, Serialize)]
#[serde(default, rename_all = "PascalCase")]
struct Group {
    #[serde(alias = "name")]
    name: String,
    #[serde(alias = "entries")]
    apps: Vec<Entry>,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            name: "默认 App 组".into(),
            apps: Vec::new(),
        }
    }
}

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "PascalCase")]
struct Entry {
    #[serde(alias = "name", skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(alias = "url")]
    url: String,
    #[serde(alias = "tabs")]
    tabs: Vec<String>,
    #[serde(alias = "width")]
    width: f64,
    #[serde(alias = "height")]
    height: f64,
    #[serde(alias = "left", skip_serializing_if = "Option::is_none")]
    left: Option<f64>,
    #[serde(alias = "top", skip_serializing_if = "Option::is_none")]
    top: Option<f64>,
    #[serde(alias = "clean", rename = "IsSuperMinimalMode")]
    clean: bool,
    #[serde(alias = "hotkey")]
    hotkey: String,
    #[serde(
        alias = "icon",
        rename = "IconPath",
        skip_serializing_if = "Option::is_none"
    )]
    icon: Option<String>,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            name: String::new(),
            url: String::new(),
            tabs: Vec::new(),
            width: 360.0,
            height: 640.0,
            left: None,
            top: None,
            clean: false,
            hotkey: String::new(),
            icon: None,
        }
    }
}

impl Entry {
    fn view(&self) -> Value {
        json!({
            "name": self.name,
            "url": self.url,
            "tabs": self.tabs,
            "width": self.width,
            "height": self.height,
            "left": self.left,
            "top": self.top,
            "clean": self.clean,
            "hotkey": self.hotkey,
            "icon": self.icon,
        })
    }
}

pub(crate) fn handle(root: &Path, op: &str, args: &Value) -> io::Result<Value> {
    match op {
        "list" => list(root),
        "selection" => {
            let selected: Option<String> = read_json(&root.join("app-group-selection.json"))?;
            Ok(json!(selected.filter(|id| {
                group_path(root, id).is_ok_and(|path| path.is_file())
            })))
        }
        "select" => {
            let _lock = lock_groups(root)?;
            let selection = args["id"].as_str().filter(|id| !id.is_empty());
            if let Some(id) = selection {
                let _ = fs::metadata(group_path(root, id)?)?;
            }
            write_json(&root.join("app-group-selection.json"), &selection)?;
            Ok(Value::Null)
        }
        "create" => {
            let _lock = lock_groups(root)?;
            let apps = args
                .get("entries")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(invalid)?
                .unwrap_or_default();
            create(
                root,
                Group {
                    name: field(args, "name")?.into(),
                    apps,
                },
            )
        }
        "get" => {
            let group = read_group(&group_path(root, field(args, "id")?)?)?;
            Ok(Value::Array(group.apps.iter().map(Entry::view).collect()))
        }
        "save" => {
            let _lock = lock_groups(root)?;
            let id = field(args, "id")?;
            let path = group_path(root, id)?;
            let mut group = read_group(&path)?;
            if let Some(expected) = args.get("expected") {
                let expected: Vec<Entry> =
                    serde_json::from_value(expected.clone()).map_err(invalid)?;
                if group.apps != expected {
                    return Err(io::Error::new(
                        ErrorKind::AlreadyExists,
                        "其他实例已修改这个 App 组，请刷新后重试。",
                    ));
                }
            }
            let entries = args
                .get("entries")
                .ok_or_else(|| invalid("缺少 App 列表。"))?;
            group.apps = serde_json::from_value(entries.clone()).map_err(invalid)?;
            validate(&mut group)?;
            write_json(&path, &group)?;
            Ok(Value::Array(group.apps.iter().map(Entry::view).collect()))
        }
        "delete" => {
            let _lock = lock_groups(root)?;
            fs::remove_file(group_path(root, field(args, "id")?)?)?;
            Ok(Value::Null)
        }
        "import" => {
            let _lock = lock_groups(root)?;
            let value = args
                .get("document")
                .ok_or_else(|| invalid("缺少 App 组 JSON。"))?;
            if !value
                .get("Apps")
                .or_else(|| value.get("entries"))
                .is_some_and(Value::is_array)
            {
                return Err(invalid("App 组文件缺少 Apps 列表。"));
            }
            let mut group: Group = serde_json::from_value(value.clone()).map_err(invalid)?;
            if let Some(name) = args
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
            {
                group.name = name.into();
            }
            if let Some(source_dir) = args.get("source_dir").and_then(Value::as_str) {
                let base = Path::new(source_dir);
                if !base.is_absolute() {
                    return Err(invalid("图标的来源目录必须使用绝对路径。"));
                }
                resolve_icons(&mut group, base)?;
            }
            create(root, group)
        }
        "export_file" => {
            let _lock = lock_groups(root)?;
            let path = Path::new(field(args, "path")?);
            if !path.is_absolute()
                || !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                return Err(invalid("请选择本地 JSON 文件作为另存位置。"));
            }
            let mut group = if let Some(id) = args["id"].as_str() {
                let source = group_path(root, id)?;
                let mut group = read_group(&source)?;
                if let Some(base) = source.parent() {
                    resolve_icons(&mut group, base)?;
                }
                group
            } else {
                Group {
                    name: path
                        .file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or("App 组")
                        .into(),
                    apps: serde_json::from_value(args["entries"].clone()).map_err(invalid)?,
                }
            };
            validate(&mut group)?;
            write_json(path, &group)?;
            Ok(json!(path))
        }
        "export" => {
            let group = read_group(&group_path(root, field(args, "id")?)?)?;
            serde_json::to_value(group).map_err(invalid)
        }
        _ => Err(invalid("未知的 App 组操作。")),
    }
}

fn groups_directory(root: &Path) -> PathBuf {
    root.join("app-groups")
}

fn field<'a>(args: &'a Value, name: &str) -> io::Result<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("App 组配置缺少必填信息。"))
}

fn invalid(reason: impl std::fmt::Display) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, reason.to_string())
}

fn lock_groups(root: &Path) -> io::Result<fs::File> {
    let directory = groups_directory(root);
    fs::create_dir_all(&directory)?;
    let lock_path = directory.join(".catalog.lock");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(&lock_path)
        {
            Ok(lock) => return Ok(lock),
            Err(error)
                if matches!(error.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn group_path(root: &Path, id: &str) -> io::Result<PathBuf> {
    if id.encode_utf16().count() > 250
        || id
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || id.trim() != id
        || !Path::new(id)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Err(invalid("无效的 App 组文件名。"));
    }
    let stem = id
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if stem.is_empty()
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(
                &stem[3..],
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
    {
        return Err(invalid("无效的 App 组文件名。"));
    }
    let path = groups_directory(root).join(id);
    match fs::symlink_metadata(&path) {
        Ok(info) if !info.is_file() => Err(invalid("App 组只能使用本地普通 JSON 文件。")),
        Ok(_) => Ok(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(path),
        Err(error) => Err(error),
    }
}

fn list(root: &Path) -> io::Result<Value> {
    let entries = match fs::read_dir(groups_directory(root)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(json!([])),
        Err(error) => return Err(error),
    };
    let mut groups = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file = entry.file_name();
        let Some(id) = file.to_str() else { continue };
        let Ok(path) = group_path(root, id) else {
            continue;
        };
        // Invalid files stay accessible for repair by filename.
        let group = read_group(&path);
        let name = match &group {
            Ok(value) if !value.name.trim().is_empty() => value.name.as_str(),
            _ => id,
        };
        let mut summary = json!({ "id": id, "name": name });
        if let Err(error) = &group {
            summary["error"] = Value::String(error.to_string());
        }
        groups.push((name.to_lowercase(), summary));
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(
        groups.into_iter().map(|(_, summary)| summary).collect(),
    ))
}

fn read_group(path: &Path) -> io::Result<Group> {
    let _ = fs::metadata(path)?;
    let document: Value = read_json(path)?;
    if !document
        .get("Apps")
        .or_else(|| document.get("entries"))
        .is_some_and(Value::is_array)
    {
        return Err(invalid("App 组文件缺少 Apps 列表。"));
    }
    let mut group: Group = serde_json::from_value(document).map_err(invalid)?;
    validate(&mut group)?;
    Ok(group)
}

fn create(root: &Path, mut group: Group) -> io::Result<Value> {
    group.name = group.name.trim().to_owned();
    if group.name.is_empty()
        || group.name.chars().any(char::is_control)
        || group.name.chars().count() > 100
    {
        return Err(invalid("请输入有效的 App 组名称。"));
    }
    validate(&mut group)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let id = format!("appgroup-{}-{now}.json", std::process::id());
    let path = group_path(root, &id)?;
    write_json(&path, &group)?;
    Ok(json!({ "id": id, "name": group.name }))
}

fn resolve_icons(group: &mut Group, base: &Path) -> io::Result<()> {
    for entry in &mut group.apps {
        if let Some(icon) = &mut entry.icon {
            if icon.starts_with("pack://") || icon.trim().is_empty() {
                continue;
            }
            let path = Path::new(icon.trim());
            if !path.is_absolute() {
                *icon = base
                    .join(path)
                    .into_os_string()
                    .into_string()
                    .map_err(|_| invalid("图标文件路径无效。"))?;
            }
        }
    }
    Ok(())
}

fn validate(group: &mut Group) -> io::Result<()> {
    let mut hotkeys = HashSet::new();
    for (index, entry) in group.apps.iter_mut().enumerate() {
        let number = index + 1;
        entry.url = entry.url.trim().to_owned();
        for tab in &mut entry.tabs {
            *tab = tab.trim().to_owned();
        }
        if !is_http_url(&entry.url) || entry.tabs.iter().any(|tab| !is_http_url(tab)) {
            return Err(invalid(format!(
                "第 {number} 个 App 的网页和标签页必须是 HTTP 或 HTTPS 地址。"
            )));
        }
        if !(200.0..=3840.0).contains(&entry.width) {
            entry.width = 360.0;
        }
        if !(150.0..=2160.0).contains(&entry.height) {
            entry.height = 640.0;
        }
        if !entry.left.zip(entry.top).is_some_and(|(left, top)| {
            left.is_finite()
                && top.is_finite()
                && left.abs() <= f64::from(i32::MAX)
                && top.abs() <= f64::from(i32::MAX)
        }) {
            entry.left = None;
            entry.top = None;
        }
        entry.icon = entry
            .icon
            .take()
            .map(|icon| icon.trim().to_owned())
            .filter(|icon| !icon.is_empty());
        if entry.icon.as_deref().is_some_and(|icon| {
            if icon.starts_with("pack://") {
                !is_bundled_icon(icon)
            } else {
                !Path::new(icon)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("ico") || ext.eq_ignore_ascii_case("png")
                    })
            }
        }) {
            return Err(invalid(format!(
                "第 {number} 个 App 的图标必须是 PNG、ICO 或内置图标。"
            )));
        }
        if entry.hotkey.trim().is_empty() {
            entry.hotkey.clear();
            continue;
        }
        entry.hotkey = normalize_hotkey(&entry.hotkey)
            .ok_or_else(|| invalid(format!("第 {number} 个 App 的快捷键无效。")))?;
        if !hotkeys.insert(entry.hotkey.clone()) {
            return Err(invalid(format!(
                "第 {number} 个 App 的快捷键与组内其他条目重复。"
            )));
        }
    }
    Ok(())
}

fn normalize_hotkey(text: &str) -> Option<String> {
    let mut parts = text.split('+').map(|part| part.trim().to_ascii_uppercase());
    let key = parts.next_back()?;
    let mut seen = [false; 4];
    for part in parts {
        let position = match part.as_str() {
            "CTRL" | "CONTROL" => 0,
            "ALT" => 1,
            "SHIFT" => 2,
            "WIN" | "WINDOWS" => 3,
            _ => return None,
        };
        if std::mem::replace(&mut seen[position], true) {
            return None;
        }
    }
    if !seen.iter().any(|set| *set) {
        return None;
    }
    let key = match key.as_bytes() {
        [key] if key.is_ascii_alphanumeric() => char::from(*key).to_string(),
        _ => {
            let f = key.strip_prefix('F')?.parse::<u8>().ok()?;
            if !(1..=24).contains(&f) {
                return None;
            }
            format!("F{f}")
        }
    };
    let mut parts: Vec<_> = ["Ctrl", "Alt", "Shift", "Win"]
        .into_iter()
        .zip(seen)
        .filter_map(|(name, used)| used.then_some(name))
        .collect();
    parts.push(&key);
    Some(parts.join(" + "))
}

pub(crate) fn desktop_shortcut(root: &Path, id: &str) -> io::Result<Value> {
    let group = read_group(&group_path(root, id)?)?;
    if group.apps.is_empty() {
        return Err(invalid("App 组为空，请先添加 App"));
    }
    let exe = std::env::current_exe()?;
    let root = std::path::absolute(root)?;
    let file = create_desktop_link(
        exe.as_os_str(),
        &group.name,
        [
            std::ffi::OsStr::new("--data-directory"),
            root.as_os_str(),
            std::ffi::OsStr::new("--launch-app-group"),
            std::ffi::OsStr::new(id),
        ],
    )?;
    Ok(json!(file))
}

pub(crate) fn create_desktop_link<'a>(
    executable: &std::ffi::OsStr,
    title: &str,
    arguments: impl IntoIterator<Item = &'a std::ffi::OsStr>,
) -> io::Result<PathBuf> {
    use webview2_com::CoTaskMemPWSTR;
    use windows::{
        core::{Interface, HSTRING},
        Win32::{
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            UI::Shell::{
                FOLDERID_Desktop, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT,
            },
        },
    };
    let base: String = title
        .chars()
        .map(|letter| {
            if letter.is_control() || "<>:\"/\\|?*".contains(letter) {
                '_'
            } else {
                letter
            }
        })
        .take(90)
        .collect();
    let base = base.trim_matches(|letter: char| letter.is_whitespace() || letter == '.');
    let base = if base.is_empty() { "网页" } else { base };
    let args = arguments
        .into_iter()
        .map(|arg| quote_argument(&arg.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(io::Error::other)?;
        let result = (|| {
            let desktop = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
                .map_err(io::Error::other)?;
            let desktop = PathBuf::from(CoTaskMemPWSTR::from(desktop).to_string());
            let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(io::Error::other)?;
            let target = HSTRING::from(executable);
            shortcut.SetPath(&target).map_err(io::Error::other)?;
            shortcut
                .SetIconLocation(&target, 0)
                .map_err(io::Error::other)?;
            shortcut
                .SetArguments(&HSTRING::from(args))
                .map_err(io::Error::other)?;
            if let Some(parent) = Path::new(executable).parent() {
                shortcut
                    .SetWorkingDirectory(&HSTRING::from(parent.as_os_str()))
                    .map_err(io::Error::other)?;
            }
            let persist = shortcut.cast::<IPersistFile>().map_err(io::Error::other)?;
            for index in 1..=200 {
                let name = if index == 1 {
                    format!("TrayChrome - {base}.lnk")
                } else {
                    format!("TrayChrome - {base} ({index}).lnk")
                };
                let path = desktop.join(name);
                match fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&path)
                {
                    Ok(file) => drop(file),
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                    Err(err) => return Err(err),
                }
                if let Err(err) = persist.Save(&HSTRING::from(path.as_os_str()), true) {
                    let _ = fs::remove_file(&path);
                    return Err(io::Error::other(err));
                }
                return Ok(path);
            }
            Err(invalid("桌面上同名快捷方式太多"))
        })();
        CoUninitialize();
        result
    }
}

fn quote_argument(argument: &str) -> String {
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for character in argument.chars() {
        if character == '\\' {
            backslashes += 1;
            continue;
        }
        let count = if character == '"' {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        quoted.extend(std::iter::repeat_n('\\', count));
        quoted.push(character);
        backslashes = 0;
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

pub(crate) fn launch_file(root: &Path, path: &Path, exe: &Path) -> io::Result<()> {
    launch_group_file(root, path, None, exe)
}

pub(crate) fn launch(root: &Path, id: &str, exe: &Path) -> io::Result<()> {
    launch_group(root, id, None, exe)?;
    if let Err(error) = handle(root, "select", &json!({"id":id})) {
        crate::diagnostics::write(format_args!("Could not remember the App group: {error}"));
    }
    Ok(())
}

pub(crate) fn launch_entry(root: &Path, id: &str, index: usize, exe: &Path) -> io::Result<()> {
    launch_group(root, id, Some(index), exe)
}

fn launch_group(root: &Path, id: &str, index: Option<usize>, exe: &Path) -> io::Result<()> {
    launch_group_file(root, &group_path(root, id)?, index, exe)
}

fn launch_group_file(root: &Path, path: &Path, index: Option<usize>, exe: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    let mut group = read_group(&path)?;
    resolve_icons(
        &mut group,
        path.parent().expect("an App group has a directory"),
    )?;
    let entries = if let Some(index) = index {
        std::slice::from_ref(
            group
                .apps
                .get(index)
                .ok_or_else(|| invalid("App 已发生变化，请刷新后重试。"))?,
        )
    } else {
        &group.apps
    };
    launch_entries(root, entries, exe)
}

pub(crate) fn launch_new(root: &Path, value: Value, exe: &Path) -> io::Result<()> {
    let entry = serde_json::from_value(value).map_err(invalid)?;
    let mut group = Group {
        name: "App".into(),
        apps: vec![entry],
    };
    validate(&mut group)?;
    resolve_icons(&mut group, &groups_directory(root))?;
    launch_entries(root, &group.apps, exe)
}

fn launch_entries(root: &Path, entries: &[Entry], exe: &Path) -> io::Result<()> {
    if entries.is_empty() {
        return Err(invalid("App 组为空，请先添加 App。"));
    }
    for entry in entries {
        if let Some(icon) = &entry.icon {
            // Detect an unusable icon before starting any of the group's processes.
            let handle = load_icon(&local_icon(root, Path::new(icon)))?;
            unsafe {
                let _ = DestroyIcon(handle);
            }
        }
    }

    let launch_dir = groups_directory(root).join(format!(
        ".launch-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(groups_directory(root))?;
    fs::create_dir(&launch_dir)?;
    let markers: Vec<_> = (0..entries.len())
        .map(|i| launch_dir.join(format!("{i}.ready")))
        .collect();
    let mut children = Vec::with_capacity(entries.len());
    let result = (|| {
        for (entry, marker) in entries.iter().zip(&markers) {
            let mut command = Command::new(exe);
            command
                .env("TRAYCHROME_STATE_DIR", root)
                .args(arguments(entry, marker));
            if let Some(parent) = exe.parent().filter(|path| !path.as_os_str().is_empty()) {
                command.current_dir(parent);
            }
            children.push(command.spawn()?);
        }
        wait_until_ready(&mut children, &markers)
    })();
    let result = result.map_err(|error| rollback(&mut children, error));
    for path in &markers {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(path.with_extension("error"));
    }
    let _ = fs::remove_dir(launch_dir);
    result
}

fn arguments(entry: &Entry, marker: &Path) -> Vec<OsString> {
    let mut args = vec!["--url".into(), entry.url.clone().into()];
    for tab in &entry.tabs {
        args.extend([OsString::from("--tab"), OsString::from(tab)]);
    }
    args.extend([
        OsString::from("--group-size"),
        OsString::from(format!(
            "{}x{}",
            entry.width.round() as i32,
            entry.height.round() as i32
        )),
        OsString::from(if entry.clean { "--clean" } else { "--unclean" }),
        OsString::from("--hidden"),
        OsString::from("--group-ready"),
        marker.as_os_str().to_owned(),
    ]);
    if let Some((left, top)) = entry.left.zip(entry.top) {
        args.extend([
            OsString::from("--group-position"),
            OsString::from(format!("{},{}", left.round() as i32, top.round() as i32)),
        ]);
    }
    if entry.hotkey.is_empty() {
        args.push("--no-instance-hotkey".into());
    } else {
        args.extend([
            OsString::from("--instance-hotkey"),
            OsString::from(&entry.hotkey),
        ]);
    }
    if let Some(icon) = &entry.icon {
        args.extend([OsString::from("--icon"), OsString::from(icon)]);
    }
    args
}

fn wait_until_ready(children: &mut [Child], markers: &[PathBuf]) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let mut all_ready = true;
        for (child, marker) in children.iter_mut().zip(markers) {
            if let Ok(message) = fs::read_to_string(marker.with_extension("error")) {
                return Err(invalid(message));
            }
            if child.try_wait()?.is_some() {
                return Err(invalid(format!(
                    "App 实例 {} 在初始化完成前退出。",
                    child.id()
                )));
            }
            all_ready &= marker.is_file();
        }
        if all_ready {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "等待 App 组实例就绪超时。",
            ));
        }
        thread::sleep(Duration::from_millis(75));
    }
}

fn rollback(children: &mut [Child], error: io::Error) -> io::Error {
    let mut failed = Vec::new();
    for child in children {
        if !matches!(child.try_wait(), Ok(Some(_))) {
            if let Err(cleanup) = child.kill().and_then(|_| child.wait().map(|_| ())) {
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    failed.push(format!("{} ({cleanup})", child.id()));
                }
            }
        }
    }
    if failed.is_empty() {
        error
    } else {
        io::Error::new(
            error.kind(),
            format!("{error} 清理以下新实例时失败：{}", failed.join("、")),
        )
    }
}

fn is_bundled_icon(path: &str) -> bool {
    path == DEFAULT_ICON
        || matches!(
            path.strip_prefix(ICON_PACK_PREFIX),
            Some(
                "alternative-icons/dingding.ico"
                    | "alternative-icons/feishu.ico"
                    | "alternative-icons/wecom.ico"
                    | "alternative-icons/weixin.ico"
            )
        )
}

const fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

const fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

const fn find_ico_frame(bytes: &[u8]) -> Option<(usize, usize, usize)> {
    if bytes.len() < 6 || word(bytes, 0) != 0 || word(bytes, 2) != 1 {
        return None;
    }
    let count = word(bytes, 4) as usize;
    let header = 6 + 16 * count;
    if bytes.len() < header {
        return None;
    }
    let mut index = 0;
    let mut best = None;
    let mut best_distance = u16::MAX;
    let mut best_depth = 0;
    while index < count {
        let at = 6 + 16 * index;
        let width = if bytes[at] == 0 {
            256
        } else {
            bytes[at] as u16
        };
        let height = if bytes[at + 1] == 0 {
            256
        } else {
            bytes[at + 1] as u16
        };
        let depth = word(bytes, at + 6);
        let length = dword(bytes, at + 8) as usize;
        let offset = dword(bytes, at + 12) as usize;
        let distance = width.abs_diff(ICON_SIZE as u16) + height.abs_diff(ICON_SIZE as u16);
        if offset >= header
            && offset <= bytes.len()
            && length > 0
            && length <= bytes.len() - offset
            && (distance < best_distance || (distance == best_distance && depth > best_depth))
        {
            best = Some((offset, length, at));
            best_distance = distance;
            best_depth = depth;
        }
        index += 1;
    }
    best
}

const fn single_frame_ico<const N: usize>(bytes: &[u8], frame: (usize, usize, usize)) -> [u8; N] {
    let (offset, _, directory) = frame;
    let mut icon = [0; N];
    icon[2] = 1;
    icon[4] = 1;
    let mut index = 0;
    while index < 12 {
        icon[6 + index] = bytes[directory + index];
        index += 1;
    }
    icon[18] = 22;
    index = 22;
    while index < N {
        icon[index] = bytes[offset + index - 22];
        index += 1;
    }
    icon
}

macro_rules! bundled_icon {
    ($path:literal) => {{
        const FILE: &[u8] = include_bytes!($path);
        const FRAME: (usize, usize, usize) =
            find_ico_frame(FILE).expect("bundled ICO has a usable image");
        static IMAGE: [u8; 22 + FRAME.1] = single_frame_ico::<{ 22 + FRAME.1 }>(FILE, FRAME);
        &IMAGE
    }};
}

fn icon_bytes(path: &Path) -> io::Result<(bool, std::borrow::Cow<'static, [u8]>)> {
    if let Some(name) = path
        .to_str()
        .and_then(|text| text.strip_prefix(ICON_PACK_PREFIX))
    {
        let image: &[u8] = match name {
            "Ampeross-Ampola-Chrome.ico" => {
                bundled_icon!("../../Resources/Ampeross-Ampola-Chrome.ico")
            }
            "alternative-icons/dingding.ico" => {
                bundled_icon!("../../Resources/alternative-icons/dingding.ico")
            }
            "alternative-icons/feishu.ico" => {
                bundled_icon!("../../Resources/alternative-icons/feishu.ico")
            }
            "alternative-icons/wecom.ico" => {
                bundled_icon!("../../Resources/alternative-icons/wecom.ico")
            }
            "alternative-icons/weixin.ico" => {
                bundled_icon!("../../Resources/alternative-icons/weixin.ico")
            }
            _ => return Err(invalid("找不到指定的内置图标。")),
        };
        return Ok((true, std::borrow::Cow::Borrowed(image)));
    }
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    let ico = extension.eq_ignore_ascii_case("ico");
    if !ico && !extension.eq_ignore_ascii_case("png") {
        return Err(invalid("图标仅支持 PNG 或 ICO 文件。"));
    }
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_ICON_BYTES {
        return Err(invalid("图标必须为小于 5 MiB 的 PNG 或 ICO 文件。"));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    fs::File::open(path)?
        .take(MAX_ICON_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ICON_BYTES {
        return Err(invalid("图标文件必须小于 5 MiB。"));
    }
    Ok((ico, std::borrow::Cow::Owned(bytes)))
}

pub(crate) fn load_icon(path: &Path) -> io::Result<HICON> {
    let (ico, bytes) = icon_bytes(path)?;
    if ico {
        let (offset, length, _) =
            find_ico_frame(&bytes).ok_or_else(|| invalid("ICO 图标格式不正确。"))?;
        icon_from_frame(&bytes[offset..offset + length])
    } else {
        png_icon(&bytes)
    }
}

pub(super) fn local_icon(root: &Path, path: &Path) -> PathBuf {
    // Previously saved icon paths include the old data directory's absolute path.
    if path.parent().and_then(Path::file_name) == Some("custom-icons".as_ref()) {
        if let Some(name) = path.file_name() {
            let current = root.join("custom-icons").join(name);
            if current.is_file() {
                return current;
            }
        }
    }
    path.to_owned()
}

pub(super) fn icon_preview(root: &Path, path: Option<&str>) -> io::Result<Value> {
    let path = Path::new(path.filter(|p| !p.is_empty()).unwrap_or(DEFAULT_ICON));
    let (ico, bytes) = icon_bytes(&local_icon(root, path))?;
    let mime = if ico { "image/x-icon" } else { "image/png" };
    Ok(json!(format!(
        "data:{mime};base64,{}",
        crate::userscripts::base64(&bytes)
    )))
}

fn icon_from_frame(bytes: &[u8]) -> io::Result<HICON> {
    unsafe { CreateIconFromResourceEx(bytes, true, 0x30000, ICON_SIZE, ICON_SIZE, LR_DEFAULTCOLOR) }
        .map_err(invalid)
}

pub(super) fn png_icon(bytes: &[u8]) -> io::Result<HICON> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return Err(invalid("PNG 图标格式不正确。"));
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().expect("PNG width"));
    let height = u32::from_be_bytes(bytes[20..24].try_into().expect("PNG height"));
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return Err(invalid("PNG 图标的尺寸须在 1–4096 像素内。"));
    }
    unsafe {
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        gdip_status(GdiplusStartup(&mut token, &input, std::ptr::null_mut()))?;
        let result = png_icon_with_gdiplus(bytes, width as i32, height as i32);
        GdiplusShutdown(token);
        result
    }
}

unsafe fn png_icon_with_gdiplus(bytes: &[u8], width: i32, height: i32) -> io::Result<HICON> {
    let stream = SHCreateMemStream(Some(bytes)).ok_or_else(|| invalid("无法读取 PNG 图标。"))?;
    let mut original = std::ptr::null_mut();
    gdip_status(GdipCreateBitmapFromStream(&stream, &mut original))?;
    let mut bitmap = std::ptr::null_mut();
    let mut graphics = std::ptr::null_mut();
    let result = (|| {
        const ARGB32: i32 = 0x0026_200a;
        gdip_status(GdipCreateBitmapFromScan0(
            ICON_SIZE,
            ICON_SIZE,
            0,
            ARGB32,
            None,
            &mut bitmap,
        ))?;
        gdip_status(GdipGetImageGraphicsContext(bitmap.cast(), &mut graphics))?;
        gdip_status(GdipGraphicsClear(graphics, 0))?;
        gdip_status(GdipSetInterpolationMode(
            graphics,
            InterpolationModeHighQualityBicubic,
        ))?;
        let edge = width.max(height);
        let w = (width * ICON_SIZE / edge).max(1);
        let h = (height * ICON_SIZE / edge).max(1);
        gdip_status(GdipDrawImageRectI(
            graphics,
            original.cast(),
            (ICON_SIZE - w) / 2,
            (ICON_SIZE - h) / 2,
            w,
            h,
        ))?;
        let mut icon = HICON::default();
        gdip_status(GdipCreateHICONFromBitmap(bitmap, &mut icon))?;
        Ok(icon)
    })();
    if !graphics.is_null() {
        GdipDeleteGraphics(graphics);
    }
    if !bitmap.is_null() {
        GdipDisposeImage(bitmap.cast());
    }
    GdipDisposeImage(original.cast());
    result
}

fn gdip_status(status: Status) -> io::Result<()> {
    if status.0 == 0 {
        Ok(())
    } else {
        Err(invalid(format!("无法读取 PNG 图标（GDI+ {}）。", status.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_arguments_preserve_spaces_quotes_and_trailing_slashes() {
        assert_eq!(quote_argument(r"C:\Data Dir\"), "\"C:\\Data Dir\\\\\"");
        assert_eq!(quote_argument("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_argument(""), "\"\"");
    }

    #[test]
    fn csharp_group_round_trips_all_layout_fields() {
        let mut group: Group = serde_json::from_value(json!({
            "Name": "工作",
            "Apps": [{
                "Url": "https://example.test/one",
                "Tabs": ["https://example.test/two"],
                "IconPath": DEFAULT_ICON,
                "Width": 750.5,
                "Height": 520,
                "Left": -1200,
                "Top": 180,
                "IsSuperMinimalMode": true,
                "Hotkey": "windows + alt + f08"
            }]
        }))
        .unwrap();
        validate(&mut group).unwrap();
        let args = arguments(&group.apps[0], Path::new("startup.ready"));
        assert_eq!(
            args,
            [
                "--url",
                "https://example.test/one",
                "--tab",
                "https://example.test/two",
                "--group-size",
                "751x520",
                "--clean",
                "--hidden",
                "--group-ready",
                "startup.ready",
                "--group-position",
                "-1200,180",
                "--instance-hotkey",
                "Alt + Win + F8",
                "--icon",
                DEFAULT_ICON
            ]
            .map(OsString::from)
        );
        let v = serde_json::to_value(&group).unwrap();
        assert_eq!(v["Apps"][0]["IconPath"], DEFAULT_ICON);
        assert_eq!(v["Apps"][0]["Width"], 750.5);
    }

    #[test]
    fn duplicate_shortcuts_and_invalid_tab_urls_are_rejected() {
        let mut group = Group {
            name: "工作".into(),
            apps: vec![
                Entry {
                    url: "http://example.test/".into(),
                    hotkey: "Control + ALT + a".into(),
                    ..Entry::default()
                },
                Entry {
                    url: "http://example.test/".into(),
                    hotkey: "Alt+Ctrl+A".into(),
                    ..Entry::default()
                },
            ],
        };
        assert!(validate(&mut group).is_err());
        group.apps[1].hotkey.clear();
        assert!(validate(&mut group).is_ok());
        assert!(arguments(&group.apps[1], Path::new("ready"))
            .contains(&OsString::from("--no-instance-hotkey")));
        group.apps[1].tabs.push("file:///C:/local.txt".into());
        assert!(validate(&mut group).is_err());
    }

    #[test]
    fn group_ids_cannot_escape_the_app_groups_directory() {
        for path in [
            "..\\apps.json",
            "../apps.json",
            "C:\\etc\\apps.json",
            "\\\\host\\apps.json",
            "shop.json.bak",
            "a.json:config",
            "CON.json",
        ] {
            assert!(group_path(Path::new("test"), path).is_err(), "{path}");
        }
        assert!(group_path(Path::new("test"), "工作.json").is_ok());
    }

    #[test]
    fn group_storage_imports_edits_exports_and_deletes_compatible_json() {
        let root =
            std::env::temp_dir().join(format!("traychrome-groups-test-{}", std::process::id()));
        let picked = handle(&root, "import", &json!({
            "document": {
                "Name": "工作",
                "Apps": [{"Url": "https://example.test/start", "Tabs": ["https://example.test/tab"]}]
            }
        })).unwrap();
        assert_eq!(picked["name"], "工作");
        assert_eq!(
            handle(&root, "list", &Value::Null).unwrap()[0]["id"],
            picked["id"]
        );
        let id = picked["id"].as_str().unwrap();
        assert_eq!(
            handle(&root, "selection", &Value::Null).unwrap(),
            Value::Null
        );
        handle(&root, "select", &json!({"id":id})).unwrap();
        assert_eq!(handle(&root, "selection", &Value::Null).unwrap(), id);
        assert!(handle(
            &root,
            "create",
            &json!({"name":"空配置", "entries":[{"url":"file:///no"}]})
        )
        .is_err());
        assert_eq!(
            handle(&root, "list", &Value::Null)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let mut rows = handle(&root, "get", &json!({"id": id})).unwrap();
        let before = rows.clone();
        rows[0]["clean"] = json!(true);
        rows[0]["width"] = json!(400);
        handle(
            &root,
            "save",
            &json!({"id": id, "entries": rows, "expected": before}),
        )
        .unwrap();
        assert!(handle(
            &root,
            "save",
            &json!({"id": id, "entries": [], "expected": before})
        )
        .is_err());
        let exported = handle(&root, "export", &json!({"id": id})).unwrap();
        assert_eq!(exported["Apps"][0]["IsSuperMinimalMode"], true);
        assert_eq!(exported["Apps"][0]["Width"], 400.0);
        assert!(handle(
            &root,
            "save",
            &json!({"id": id, "entries": [{"url": "file:///no"}]})
        )
        .is_err());
        assert_eq!(
            exported,
            handle(&root, "export", &json!({"id": id})).unwrap()
        );
        handle(&root, "delete", &json!({"id": id})).unwrap();
        assert_eq!(handle(&root, "list", &Value::Null).unwrap(), json!([]));
        assert_eq!(
            handle(&root, "selection", &Value::Null).unwrap(),
            Value::Null
        );
        let directory = groups_directory(&root);
        fs::remove_file(root.join("app-group-selection.json")).unwrap();
        fs::remove_file(root.join("app-group-selection.json.lock")).unwrap();
        fs::remove_file(directory.join(".catalog.lock")).unwrap();
        fs::remove_file(directory.join(id).with_extension("json.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn partial_group_start_rolls_back_only_the_children_in_its_batch() {
        let directory = std::env::temp_dir().join(format!(
            "traychrome-group-start-test-{}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        let ready = directory.join("0.ready");
        let failure = directory.join("1.ready");
        let unrelated = directory.join("unrelated.ready");
        let fixture = |role: &str, marker: &Path| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "groups::tests::launcher_fixture_process"])
                .env("TRAYCHROME_GROUP_TEST_ROLE", role)
                .env("TRAYCHROME_GROUP_TEST_MARKER", marker)
                .spawn()
                .unwrap()
        };
        let mut existing = fixture("ready", &unrelated);
        wait_until_ready(
            std::slice::from_mut(&mut existing),
            std::slice::from_ref(&unrelated),
        )
        .unwrap();
        let mut batch = [fixture("ready", &ready), fixture("error", &failure)];
        let error = wait_until_ready(&mut batch, &[ready.clone(), failure.clone()]).unwrap_err();
        let error = rollback(&mut batch, error);
        assert!(error.to_string().contains("fixture failed"));
        assert!(batch
            .iter_mut()
            .all(|child| child.try_wait().unwrap().is_some()));
        assert!(existing.try_wait().unwrap().is_none());
        existing.kill().unwrap();
        existing.wait().unwrap();
        for marker in [ready, failure.with_extension("error"), unrelated] {
            match fs::remove_file(marker) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => panic!("{error}"),
            }
        }
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn launcher_fixture_process() {
        let Some(role) = std::env::var_os("TRAYCHROME_GROUP_TEST_ROLE") else {
            return;
        };
        let marker = PathBuf::from(std::env::var_os("TRAYCHROME_GROUP_TEST_MARKER").unwrap());
        if role == "error" {
            fs::write(marker.with_extension("error"), b"fixture failed").unwrap();
        } else {
            fs::write(marker, b"ready").unwrap();
        }
        thread::sleep(Duration::from_secs(15));
    }

    #[test]
    fn png_icon_can_be_decoded_and_scaled_with_gdiplus() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"));
        let resource = Path::new(file!())
            .parent()
            .unwrap()
            .join("../../Resources/Ampeross-Ampola-Chrome.256.png");
        let full = path.join(resource);
        let icon = load_icon(&full).unwrap();
        assert!(!icon.is_invalid());
        unsafe { DestroyIcon(icon).unwrap() };
    }

    #[test]
    fn bundled_csharp_icons_can_be_loaded_without_the_csharp_executable() {
        for icon in [
            DEFAULT_ICON,
            "pack://application:,,,/Resources/alternative-icons/feishu.ico",
        ] {
            let icon = load_icon(Path::new(icon)).unwrap();
            assert!(!icon.is_invalid());
            unsafe { DestroyIcon(icon).unwrap() };
        }
    }
}
