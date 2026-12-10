use super::*;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Seek},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

const SNAPSHOT_TIMER: usize = 81;
const PROFILE: PCWSTR = w!("TrayChromeRust.InstanceProfile");
const DATA_PROFILE: PCWSTR = w!("TrayChromeRust.DataProfile");
const BROWSER_PID: PCWSTR = w!("TrayChromeRust.WebViewProcess");
const DELETE_ON_CLOSE: u32 = 0x04000000;

fn home(root: &Path) -> PathBuf {
    root.join("instances")
}

fn profile(root: &Path) -> io::Result<usize> {
    let mut hash = DefaultHasher::new();
    for path in [std::env::current_exe()?, root.to_owned()] {
        fs::canonicalize(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .to_lowercase()
            .hash(&mut hash);
    }
    Ok(hash.finish() as usize | 1)
}

pub(super) unsafe fn register(hwnd: HWND, root: &Path) -> io::Result<()> {
    let value = profile(root)?;
    SetPropW(hwnd, PROFILE, Some(HANDLE(value as *mut _))).map_err(io::Error::other)?;
    SetPropW(
        hwnd,
        DATA_PROFILE,
        Some(HANDLE(data_profile(root)? as *mut _)),
    )
    .map_err(io::Error::other)
}

fn data_profile(root: &Path) -> io::Result<usize> {
    let mut hash = DefaultHasher::new();
    fs::canonicalize(root)?
        .to_string_lossy()
        .to_lowercase()
        .hash(&mut hash);
    Ok(hash.finish() as usize | 1)
}

pub(super) unsafe fn set_browser_pid(hwnd: HWND, pid: u32) {
    if pid != 0 {
        let _ = SetPropW(hwnd, BROWSER_PID, Some(HANDLE(pid as usize as *mut _)));
    }
}

pub(super) fn request_wipe_exit(root: &Path) -> io::Result<Vec<u32>> {
    let mut processes = Vec::new();
    for (pid, hwnd) in windows_with(DATA_PROFILE, data_profile(root)?)? {
        processes.push(pid);
        unsafe {
            let browser = GetPropW(hwnd, BROWSER_PID).0 as usize as u32;
            if browser != 0 {
                processes.push(browser);
            }
            let _ = PostMessageW(
                Some(hwnd),
                privacy_wipe::EXIT_FOR_WIPE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    Ok(processes)
}

fn windows(root: &Path) -> io::Result<Vec<(u32, HWND)>> {
    windows_with(PROFILE, profile(root)?)
}

fn windows_with(property: PCWSTR, profile: usize) -> io::Result<Vec<(u32, HWND)>> {
    struct Search {
        property: PCWSTR,
        profile: usize,
        found: Vec<(u32, HWND)>,
    }
    unsafe extern "system" fn collect(hwnd: HWND, state: LPARAM) -> windows::core::BOOL {
        let search = &mut *(state.0 as *mut Search);
        if GetPropW(hwnd, search.property).0 as usize == search.profile {
            let mut class = [0u16; 32];
            let length = GetClassNameW(hwnd, &mut class).max(0) as usize;
            if class[..length]
                .iter()
                .copied()
                .eq("TrayChromeRustPrototype".encode_utf16())
            {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid != 0 {
                    search.found.push((pid, hwnd));
                }
            }
        }
        true.into()
    }
    let mut search = Search {
        property,
        profile,
        found: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(collect), LPARAM((&mut search as *mut Search) as isize))
            .map_err(io::Error::other)?;
    }
    search.found.sort_by_key(|(pid, _)| *pid);
    Ok(search.found)
}

pub(super) unsafe fn schedule(hwnd: HWND) {
    SetTimer(Some(hwnd), SNAPSHOT_TIMER, 250, None);
}

pub(super) unsafe fn timer(hwnd: HWND, id: usize) -> bool {
    if id != SNAPSHOT_TIMER {
        return false;
    }
    let _ = KillTimer(Some(hwnd), SNAPSHOT_TIMER);
    mutate(|app| {
        if app.visibility_fade.is_some() {
            schedule(hwnd);
        } else {
            let _ = publish(app);
        }
    });
    true
}

pub(super) fn publish(app: &App) -> io::Result<()> {
    if app.privacy_wiping {
        return Err(manager::invalid("隐私模式正在清除数据"));
    }
    let id = std::process::id();
    data::write_json(
        &home(&app.data_root).join(format!("{id}.json")),
        &json!({
            "pid": id, "window": app.hwnd.0 as usize,
            "entry": if app.privacy_locked { json!({"url": "", "tabs": []}) } else { app.group_entry() },
            "visible": app.visible,
            "exe": std::env::current_exe()?,
        }),
    )
}

pub(super) unsafe fn remove(hwnd: HWND, root: &Path) {
    let _ = RemovePropW(hwnd, PROFILE);
    let _ = RemovePropW(hwnd, DATA_PROFILE);
    let _ = RemovePropW(hwnd, BROWSER_PID);
    let pid = std::process::id();
    let home = home(root);
    let _ = fs::remove_file(home.join(format!("{pid}.json")));
}

fn exchange(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM, timeout_ms: u32) -> bool {
    let mut reply = 0;
    unsafe {
        SendMessageTimeoutW(
            hwnd,
            message,
            wp,
            lp,
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            timeout_ms,
            Some(&mut reply),
        )
        .0 != 0
            && reply == 1
    }
}

fn snapshot(root: &Path, pid: u32, hwnd: HWND) -> io::Result<Value> {
    let error = || io::Error::other(format!("实例 {pid} 未返回窗口快照，请稍后重试。"));
    if !exchange(hwnd, INSTANCE_SNAPSHOT, WPARAM(0), LPARAM(0), 1500) {
        return Err(error());
    }
    let row: Value = data::read_json(&home(root).join(format!("{pid}.json")))?;
    if row["pid"] != pid || row["window"] != hwnd.0 as usize || !row["entry"].is_object() {
        return Err(error());
    }
    Ok(row)
}

pub(super) fn current(root: &Path) -> io::Result<Value> {
    let mut rows = Vec::new();
    let mut unavailable = Vec::new();
    for (pid, hwnd) in windows(root)? {
        match snapshot(root, pid, hwnd) {
            Ok(row) => rows.push(row),
            Err(_) => unavailable.push(pid),
        }
    }
    Ok(json!({"local":std::process::id(),"rows":rows,"unavailable":unavailable}))
}

pub(super) fn capture(root: &Path) -> io::Result<Vec<Value>> {
    let running = windows(root)?;
    if running.is_empty() {
        return Err(manager::invalid("没有可保存的运行实例。"));
    }
    let mut entries = Vec::with_capacity(running.len());
    let mut hotkeys = HashSet::new();
    for &(pid, hwnd) in &running {
        let mut row = snapshot(root, pid, hwnd)
            .map_err(|error| io::Error::other(format!("无法读取实例 {pid} 的完整配置：{error}")))?;
        let mut entry = row["entry"].take();
        if let Some(hotkey) = entry["hotkey"].as_str().and_then(Hotkey::parse) {
            let label = hotkey.label();
            if !hotkeys.insert(label) {
                entry["hotkey"] = Value::String(String::new());
            }
        }
        entries.push(entry);
    }
    if windows(root)? != running {
        return Err(manager::invalid("运行中的 App 列表已变化，请重新保存。"));
    }
    Ok(entries)
}

pub(super) fn command(root: &Path, operation: &str, args: &Value) -> io::Result<Value> {
    let Some(pid) = args["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()) else {
        return Err(manager::invalid("请选择运行中的 App"));
    };
    let hwnd = windows(root)?
        .into_iter()
        .find_map(|(id, hwnd)| (id == pid).then_some(hwnd))
        .ok_or_else(|| manager::invalid("该 App 已关闭，请刷新列表"))?;
    if matches!(operation, "apply_instance" | "change_instance_icon") {
        if operation == "apply_instance" {
            normalize_entry(&args["entry"])?;
        }
        return send_edit(root, pid, hwnd, operation, args);
    }
    unsafe {
        match operation {
            "show_instance" => PostMessageW(Some(hwnd), ACTION, WPARAM(SHOW_INSTANCE), LPARAM(0)),
            "close_instance" => PostMessageW(Some(hwnd), ACTION, WPARAM(EXIT), LPARAM(0)),
            _ => return Err(manager::invalid("未知的 App 操作")),
        }
        .map_err(io::Error::other)?;
    }
    Ok(Value::Null)
}

fn request_path(root: &Path, target: u32, sender: usize, serial: usize) -> PathBuf {
    home(root).join(format!("edit-{target}-{sender}-{serial}.json"))
}

fn send_edit(
    root: &Path,
    pid: u32,
    hwnd: HWND,
    operation: &str,
    args: &Value,
) -> io::Result<Value> {
    static SERIAL: AtomicUsize = AtomicUsize::new(1);
    let sender = std::process::id() as usize;
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    fs::create_dir_all(home(root))?;
    // Both processes acknowledge on this file. Closing the last handle also cleans up a timed-out request.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .custom_flags(DELETE_ON_CLOSE)
        .open(request_path(root, pid, sender, serial))?;
    serde_json::to_writer(&mut file, &json!({"op":operation,"args":args}))?;
    if !exchange(
        hwnd,
        INSTANCE_UPDATE,
        WPARAM(sender),
        LPARAM(serial as isize),
        6000,
    ) {
        return Err(io::Error::other(format!(
            "实例 {pid} 未确认修改，请刷新后核对。"
        )));
    }
    file.rewind()?;
    match serde_json::from_reader::<_, Option<String>>(&mut file)? {
        None => Ok(Value::Null),
        Some(error) => Err(io::Error::other(error)),
    }
}

fn normalize_entry(entry: &Value) -> io::Result<Vec<String>> {
    let start = entry["url"]
        .as_str()
        .ok_or_else(|| manager::invalid("请填写网址"))?;
    let urls: Vec<_> = std::iter::once(start)
        .chain(
            entry["tabs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .map(|url| {
            if url.contains("://") {
                url.to_owned()
            } else {
                format!("https://{url}")
            }
        })
        .collect();
    if urls.iter().any(|url| !data::is_http_url(url)) {
        return Err(manager::invalid("App 仅支持有效的 HTTP / HTTPS 网址"));
    }
    let hotkey = entry["hotkey"].as_str().unwrap_or_default();
    if !hotkey.is_empty() && Hotkey::parse(hotkey).is_none() {
        return Err(manager::invalid("请输入有效的快捷键组合，例如 Ctrl+Alt+1"));
    }
    Ok(urls)
}

pub(super) unsafe fn apply(app: &mut App, sender: usize, serial: usize) -> io::Result<()> {
    if app.privacy_locked || app.privacy_wiping {
        return Err(manager::invalid("该 App 已进入隐私锁定"));
    }
    let path = request_path(&app.data_root, std::process::id(), sender, serial);
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut bytes = Vec::new();
    (&mut file).take(1024 * 1024).read_to_end(&mut bytes)?;
    let request: Value = data::parse_json(&bytes)?;
    let args = &request["args"];
    let result = if app.group_switch || app.environment.is_none() {
        Err(manager::invalid("该 App 正在启动或切换组，请稍后重试。"))
    } else {
        match request["op"].as_str() {
            Some("apply_instance") => normalize_entry(&args["entry"])
                .and_then(|urls| app.apply_group_entry(&args["entry"], urls)),
            Some("change_instance_icon") => app.apply_group_icon(args["icon"].as_str()),
            _ => Err(manager::invalid("未知的 App 操作")),
        }
    };
    file.set_len(0)?;
    file.rewind()?;
    serde_json::to_writer(&mut file, &result.err().map(|error| error.to_string()))?;
    Ok(())
}
