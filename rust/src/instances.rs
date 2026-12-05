use super::*;
use serde_json::{json, Value};
use std::{io, path::Path};

const SNAPSHOT_TIMER: usize = 81;

fn home(root: &Path) -> PathBuf {
    root.join("instances")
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
        let root = home(&app.data_root);
        let id = std::process::id();
        let _ = data::write_json(
            &root.join(format!("{id}.json")),
            &json!({
                "pid": id, "window": app.hwnd.0 as usize, "entry": app.group_entry(), "visible": app.visible,
                "exe": std::env::current_exe().ok(),
            }),
        );
    });
    true
}

pub(super) fn remove(root: &Path) {
    let pid = std::process::id();
    let home = home(root);
    let _ = std::fs::remove_file(home.join(format!("{pid}.json")));
    let _ = std::fs::remove_file(home.join(format!("{pid}.request.json")));
}

fn live_window(value: &Value) -> Option<HWND> {
    let exe = std::env::current_exe().ok()?;
    if !value["exe"]
        .as_str()?
        .eq_ignore_ascii_case(&exe.to_string_lossy())
    {
        return None;
    }
    let hwnd = HWND(value["window"].as_u64()? as usize as *mut _);
    let intended = value["pid"].as_u64()? as u32;
    let mut pid = 0;
    let mut name = [0u16; 64];
    unsafe {
        let len = GetClassNameW(hwnd, &mut name);
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == intended
            && len > 0
            && String::from_utf16_lossy(&name[..len as usize]) == "TrayChromeRustPrototype"
        {
            Some(hwnd)
        } else {
            None
        }
    }
}

pub(super) fn current(root: &Path) -> Value {
    let mut rows: Vec<Value> = std::fs::read_dir(home(root))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|file| file.strip_suffix(".json"))
                .and_then(|stem| stem.parse::<u32>().ok())
                .is_some()
        })
        .filter_map(|entry| data::read_json(&entry.path()).ok())
        .filter(|row| live_window(row).is_some())
        .collect();
    rows.sort_by_key(|row| row["pid"].as_u64());
    json!({"local":std::process::id(),"rows":rows})
}

pub(super) fn command(root: &Path, operation: &str, args: &Value) -> io::Result<Value> {
    let Some(pid) = args["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()) else {
        return Err(manager::invalid("请选择运行中的 App"));
    };
    let value: Value = data::read_json(&home(root).join(format!("{pid}.json")))?;
    let hwnd = live_window(&value).ok_or_else(|| manager::invalid("该 App 已关闭，请刷新列表"))?;
    unsafe {
        match operation {
            "show_instance" => PostMessageW(Some(hwnd), ACTION, WPARAM(SHOW_INSTANCE), LPARAM(0)),
            "close_instance" => PostMessageW(Some(hwnd), ACTION, WPARAM(EXIT), LPARAM(0)),
            "apply_instance" => {
                let entry = args["entry"].clone();
                normalize_entry(&entry)?;
                data::update_json::<Vec<Value>, _>(
                    &home(root).join(format!("{pid}.request.json")),
                    |queue| {
                        queue.push(entry);
                        Ok(())
                    },
                )?;
                PostMessageW(Some(hwnd), INSTANCE_UPDATE, WPARAM(0), LPARAM(0))
            }
            _ => return Err(manager::invalid("未知的 App 操作")),
        }
        .map_err(io::Error::other)?;
    }
    Ok(Value::Null)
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

pub(super) unsafe fn apply(app: &mut App) {
    let path = home(&app.data_root).join(format!("{}.request.json", std::process::id()));
    if let Ok(entries) =
        data::update_json::<Vec<Value>, _>(&path, |queue| Ok(std::mem::take(queue)))
    {
        if let Some(entry) = entries.last() {
            match normalize_entry(entry) {
                Ok(urls) => app.apply_group_entry(entry, urls),
                Err(err) => show_error(app.hwnd, &Error::new(E_INVALIDARG, err.to_string())),
            }
        }
    }
}
