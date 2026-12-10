use crate::data::{is_http_url, read_json, update_json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoTaskMemPWSTR,
    ContextMenuRequestedEventHandler, CustomItemSelectedEventHandler,
    FrameChildFrameCreatedEventHandler, FrameCreatedEventHandler, FrameDestroyedEventHandler,
    FrameNavigationStartingEventHandler, FrameWebMessageReceivedEventHandler,
    Microsoft::Web::WebView2::Win32::*, NavigationStartingEventHandler,
    WebMessageReceivedEventHandler,
};
use windows::{
    core::{w, Interface, Result, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG},
        System::Com::CoCreateGuid,
        UI::Shell::{
            SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
            FO_DELETE, SHFILEOPSTRUCTW,
        },
        UI::WindowsAndMessaging::PostMessageW,
    },
};

mod http;
mod native;
pub(crate) use http::{dispatch_http, XHR_STEP};
pub(crate) use native::{dispatch as dispatch_native, MESSAGE as NATIVE_ACTION};

const MAX_SCRIPT: u64 = 5 * 1024 * 1024;
const MAX_DEPENDENCY: u64 = 10 * 1024 * 1024;
const MAX_DEPENDENCIES: usize = 16;
const MAX_VALUES: usize = 512 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const TEMPLATE: &str = r#"// ==UserScript==
// @name         新脚本
// @namespace    traychrome
// @version      0.1
// @description
// @match        https://example.com/*
// @grant        none
// ==/UserScript==

(function () {
    'use strict';

})();
"#;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Script {
    id: String,
    name: String,
    namespace: String,
    version: String,
    description: String,
    run_at: String,
    enabled: bool,
    no_frames: bool,
    matches: Vec<String>,
    includes: Vec<String>,
    excludes: Vec<String>,
    exclude_matches: Vec<String>,
    grants: Vec<String>,
    connects: Vec<String>,
    requires: Vec<String>,
    resources: BTreeMap<String, String>,
    meta: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Disabled {
    #[serde(default, rename = "Disabled", alias = "disabled")]
    disabled: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    requires: BTreeMap<String, String>,
    resources: BTreeMap<String, Resource>,
}

#[derive(Default, Serialize, Deserialize)]
struct Resource {
    mime: String,
    base64: String,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn parse(code: &str, id: &str) -> io::Result<Script> {
    if code.len() as u64 > MAX_SCRIPT {
        return Err(invalid("用户脚本超过 5 MiB"));
    }
    let mut script = Script {
        id: id.into(),
        enabled: true,
        run_at: "document-idle".into(),
        ..Default::default()
    };
    let mut started = false;
    let mut done = false;
    let mut localized = String::new();
    for raw in code.trim_start_matches('\u{feff}').lines() {
        let Some(line) = raw.trim_start().strip_prefix("//") else {
            continue;
        };
        let line = line.trim();
        if !started {
            if line == "==UserScript==" {
                started = true;
                script.meta.push_str(raw);
                script.meta.push('\n');
            }
            continue;
        }
        script.meta.push_str(raw);
        script.meta.push('\n');
        if line == "==/UserScript==" {
            done = true;
            break;
        }
        let Some(field) = line.strip_prefix('@') else {
            continue;
        };
        let (key, value) = field.split_once(char::is_whitespace).unwrap_or((field, ""));
        let value = value.trim();
        if key.eq_ignore_ascii_case("noframes") {
            script.no_frames = true;
        }
        if value.is_empty() {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "name" => script.name = value.into(),
            "name:zh-cn" | "name:zh" if localized.is_empty() => localized = value.into(),
            "namespace" => script.namespace = value.into(),
            "version" => script.version = value.into(),
            "description" if script.description.is_empty() => script.description = value.into(),
            "match" => script.matches.push(value.into()),
            "include" => script.includes.push(value.into()),
            "exclude" => script.excludes.push(value.into()),
            "exclude-match" => script.exclude_matches.push(value.into()),
            "grant" => script.grants.push(value.into()),
            "connect" => script.connects.push(value.into()),
            "require" => script.requires.push(value.into()),
            "resource" => {
                if let Some((name, url)) = value.split_once(char::is_whitespace) {
                    script.resources.insert(name.into(), url.trim().into());
                }
            }
            "run-at" => {
                script.run_at = match value.to_ascii_lowercase().as_str() {
                    "document-start" => "document-start",
                    "document-end" | "document-body" => "document-end",
                    _ => "document-idle",
                }
                .into()
            }
            _ => {}
        }
    }
    if !done {
        return Err(invalid(
            "缺少 // ==UserScript== ... // ==/UserScript== 元数据块",
        ));
    }
    if !localized.is_empty() {
        script.name = localized;
    } else if script.name.is_empty() {
        script.name = if id.is_empty() {
            "未命名脚本".into()
        } else {
            id[..id.len().saturating_sub(8)].into()
        };
    }
    Ok(script)
}

#[derive(Serialize)]
struct Pattern {
    source: String,
    flags: &'static str,
}

fn escaped(text: &str, glob: bool) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch == '*' && glob {
            out.push_str(".*");
        } else {
            if r"\.^$|?*+()[]{}".contains(ch) {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out
}

fn include_pattern(input: &str) -> Pattern {
    if let Some(body) = input.strip_prefix('/') {
        if let Some((source, flags)) = body.rsplit_once('/') {
            return Pattern {
                source: source.into(),
                flags: if flags.contains('i') { "i" } else { "" },
            };
        }
    }
    Pattern {
        source: format!(
            "^{}$",
            escaped(input, true).replace(r"\.tld", r"\.[a-z]{2,}(?:\.[a-z]{2,})?")
        ),
        flags: "i",
    }
}

fn match_pattern(input: &str) -> Pattern {
    if input == "<all_urls>" {
        return Pattern {
            source: "^https?://".into(),
            flags: "",
        };
    }
    let Some((scheme, domain_path)) = input.split_once("://") else {
        return include_pattern(input);
    };
    if !matches!(scheme, "*" | "http" | "https") {
        return include_pattern(input);
    }
    let (host, path) = domain_path
        .find('/')
        .map_or((domain_path, "/"), |slash| domain_path.split_at(slash));
    let scheme = if scheme == "*" { "https?" } else { scheme };
    let mut host_source = match host {
        "*" => "[^/]*".into(),
        host if host.starts_with("*.") => format!(r"(?:[^/]*\.)?{}", escaped(&host[2..], false)),
        host => escaped(host, false),
    };
    if host != "*" && !host.contains(':') {
        host_source.push_str(r"(?::\d+)?");
    }
    Pattern {
        source: format!(r"^{scheme}://{host_source}{}(?:#.*)?$", escaped(path, true)),
        flags: "",
    }
}

fn reserved(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || matches!(
        stem.strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT")),
        Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    )
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() > 8
        && id.encode_utf16().count() <= 192
        && id.to_ascii_lowercase().ends_with(".user.js")
        && !id.starts_with('.')
        && !id
            .chars()
            .any(|ch| ch.is_control() || "<>:\"/\\|?*".contains(ch))
        && !reserved(id)
}

fn regular_metadata(path: &Path) -> io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid("脚本文件必须是脚本目录中的普通文件"));
    }
    Ok(meta)
}

fn read_text(path: &Path, max: u64) -> io::Result<String> {
    let meta = regular_metadata(path)?;
    if meta.len() > max {
        return Err(invalid("脚本文件过大"));
    }
    let mut buffer = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut buffer)?;
    if buffer.len() as u64 > max {
        return Err(invalid("脚本文件过大"));
    }
    String::from_utf8(buffer)
        .map(|text| text.trim_start_matches('\u{feff}').to_owned())
        .map_err(|_| invalid("脚本必须使用 UTF-8 编码"))
}

fn scripts_directory(root: &Path) -> PathBuf {
    root.join("userscripts")
}

fn ensure_directory(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    if fs::symlink_metadata(directory)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(invalid("脚本目录不能是重解析点"));
    }
    Ok(())
}

fn lock_directory(directory: &Path) -> io::Result<File> {
    ensure_directory(directory)?;
    let path = directory.join(".scripts.lock");
    for _ in 0..60 {
        match OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(&path)
        {
            Err(error) if error.raw_os_error() == Some(32) => {
                thread::sleep(Duration::from_millis(16))
            }
            result => return result,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "脚本正在被另一个实例更新",
    ))
}

fn load(directory: &Path) -> io::Result<Vec<(Script, String)>> {
    let mut scripts = Vec::new();
    let files = match fs::read_dir(directory) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(scripts),
        Err(error) => return Err(error),
    };
    let state: Disabled = read_json(&directory.join(".state.json"))?;
    for file in files {
        let file = file?;
        let Some(id) = file
            .file_name()
            .into_string()
            .ok()
            .filter(|id| valid_id(id))
        else {
            continue;
        };
        if let Ok(code) = read_text(&file.path(), MAX_SCRIPT) {
            if let Ok(mut script) = parse(&code, &id) {
                script.enabled = !state
                    .disabled
                    .iter()
                    .any(|record| record.eq_ignore_ascii_case(&id));
                scripts.push((script, code));
            }
        }
    }
    scripts.sort_by_cached_key(|(script, _)| script.id.to_lowercase());
    Ok(scripts)
}

fn change_enabled(directory: &Path, id: &str, enabled: bool) -> io::Result<()> {
    update_json(&directory.join(".state.json"), |state: &mut Disabled| {
        state
            .disabled
            .retain(|other| !other.eq_ignore_ascii_case(id));
        if !enabled {
            state.disabled.push(id.into());
        }
        Ok(())
    })
}

fn new_id(directory: &Path, name: &str) -> String {
    let mut safe: String = name
        .chars()
        .filter(|ch| !ch.is_control() && !r#"<>:"/\|?*"#.contains(*ch))
        .take(60)
        .collect();
    safe = safe
        .trim_matches(|ch: char| ch == '.' || ch.is_whitespace())
        .into();
    if safe.is_empty() || reserved(&safe) {
        safe = "script".into();
    }
    for index in 1.. {
        let candidate = if index == 1 {
            format!("{safe}.user.js")
        } else {
            format!("{safe} ({index}).user.js")
        };
        if !directory.join(&candidate).exists() {
            return candidate;
        }
    }
    unreachable!()
}

fn atomic_script(directory: &Path, id: &str, text: &str) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = directory.join(id);
    let temp = directory.join(format!(
        ".save-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn file_id(args: &Value) -> io::Result<&str> {
    args["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or_else(|| invalid("无效的脚本文件名"))
}

pub(super) fn download(url: &str, max: u64, timeout: Duration) -> io::Result<Vec<u8>> {
    if !is_http_url(url) {
        return Err(invalid("仅支持 HTTP / HTTPS 下载地址"));
    }
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut child = Command::new(Path::new(&system_root).join(r"System32\curl.exe"))
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--location",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "10",
        ])
        .arg("--max-time")
        .arg(format!("{:.3}", timeout.as_secs_f64().max(0.001)))
        .args([
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
            "--globoff",
            "--max-filesize",
        ])
        .arg(max.to_string())
        .args([
            "--user-agent",
            "Mozilla/5.0 TrayChrome-UserScript",
            "--",
            url,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("stdout is piped")
        .take(max + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > max {
        let _ = child.kill();
        let _ = child.wait();
        read?;
        return Err(invalid("下载文件超过大小限制"));
    }
    if !child.wait()?.success() {
        return Err(io::Error::other("HTTP 下载失败或超过大小限制"));
    }
    Ok(bytes)
}

fn preview(url: &str) -> io::Result<Value> {
    let text = String::from_utf8(download(url, MAX_SCRIPT, Duration::from_secs(30))?)
        .map_err(|_| invalid("脚本必须使用 UTF-8 编码"))?;
    let mut result = serde_json::to_value(parse(&text, "")?)?;
    result["text"] = Value::String(text.trim_start_matches('\u{feff}').to_string());
    result["source"] = Value::String(url.into());
    Ok(result)
}

fn cache_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(".cache-rust").join(format!("{id}.json"))
}

fn refresh_dependencies(directory: &Path, script: &Script) -> Vec<String> {
    let mut warnings = Vec::new();
    if script.requires.is_empty() && script.resources.is_empty() {
        return warnings;
    }
    let path = cache_path(directory, &script.id);
    if let Err(error) = ensure_directory(path.parent().expect("cache parent")) {
        return vec![error.to_string()];
    }
    let existing: Cache = read_json(&path).unwrap_or_default();
    let mut additions = Cache::default();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut total = 0;
    if script.requires.len() + script.resources.len() > MAX_DEPENDENCIES {
        warnings.push(format!("单个脚本最多支持 {MAX_DEPENDENCIES} 个依赖与资源"));
    }
    let mut remaining = MAX_DEPENDENCIES;
    for url in script.requires.iter().take(MAX_DEPENDENCIES) {
        remaining -= 1;
        if existing.requires.contains_key(url) || additions.requires.contains_key(url) {
            continue;
        }
        let time_left = deadline.saturating_duration_since(Instant::now());
        if time_left.is_zero() {
            warnings.push("脚本依赖下载超时".into());
            break;
        }
        match download(url, MAX_DEPENDENCY, time_left).and_then(|bytes| {
            String::from_utf8(bytes).map_err(|_| invalid("脚本依赖必须使用 UTF-8 编码"))
        }) {
            Ok(text) if total + text.len() <= 20 * 1024 * 1024 => {
                total += text.len();
                additions.requires.insert(url.clone(), text);
            }
            Ok(_) => warnings.push(format!("{url}：脚本依赖总大小超过限制")),
            Err(error) => warnings.push(format!("{url}：{error}")),
        }
    }
    for url in script.resources.values().take(remaining) {
        if existing.resources.contains_key(url) || additions.resources.contains_key(url) {
            continue;
        }
        let time_left = deadline.saturating_duration_since(Instant::now());
        if time_left.is_zero() {
            warnings.push("脚本资源下载超时".into());
            break;
        }
        match download(url, MAX_DEPENDENCY, time_left) {
            Ok(bytes) if total + bytes.len() <= 20 * 1024 * 1024 => {
                total += bytes.len();
                additions.resources.insert(
                    url.clone(),
                    Resource {
                        mime: mime_from_url(url).into(),
                        base64: base64(&bytes),
                    },
                );
            }
            Ok(_) => warnings.push(format!("{url}：脚本资源总大小超过限制")),
            Err(error) => warnings.push(format!("{url}：{error}")),
        }
    }
    if let Err(error) = update_json(&path, |stored: &mut Cache| {
        let current = read_text(&directory.join(&script.id), MAX_SCRIPT)
            .and_then(|code| parse(&code, &script.id))?;
        stored.requires.extend(additions.requires);
        stored.resources.extend(additions.resources);
        stored
            .requires
            .retain(|key, _| current.requires.contains(key));
        stored
            .resources
            .retain(|key, _| current.resources.values().any(|url| url == key));
        Ok(())
    }) {
        warnings.push(format!("无法保存依赖缓存：{error}"));
    }
    warnings
}

fn mime_from_url(url: &str) -> &str {
    match url
        .split(['?', '#'])
        .next()
        .and_then(|path| path.rsplit_once('.'))
        .map(|(_, ext)| ext)
        .unwrap_or_default()
    {
        "png" => "image/png",
        "jpeg" | "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "css" => "text/css",
        "json" => "application/json",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

pub(super) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = u32::from(chunk[0]);
        let b = u32::from(*chunk.get(1).unwrap_or(&0));
        let c = u32::from(*chunk.get(2).unwrap_or(&0));
        let combined = (a << 16) | (b << 8) | c;
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            text.push(if index > chunk.len() {
                '='
            } else {
                ALPHABET[((combined >> shift) & 63) as usize] as char
            });
        }
    }
    text
}

pub(crate) fn handle(root: &Path, op: &str, args: &Value) -> io::Result<Value> {
    let directory = scripts_directory(root);
    match op {
        "list" => Ok(serde_json::to_value(
            load(&directory)?
                .into_iter()
                .map(|(script, _)| script)
                .collect::<Vec<_>>(),
        )?),
        "template" => Ok(json!({"text": TEMPLATE})),
        "get" => Ok(json!({"text": read_text(&directory.join(file_id(args)?), MAX_SCRIPT)?})),
        "folder" => {
            ensure_directory(&directory)?;
            Command::new("explorer.exe").arg(&directory).spawn()?;
            Ok(Value::Null)
        }
        "preview" => {
            let url = args["url"]
                .as_str()
                .ok_or_else(|| invalid("缺少脚本网址"))?
                .trim();
            if url.contains("://") {
                preview(url)
            } else {
                preview(&format!("https://{url}"))
            }
        }
        "save" => {
            let text = args["text"]
                .as_str()
                .ok_or_else(|| invalid("缺少脚本文本"))?;
            let mut parsed = parse(text, "")?;
            let owner = lock_directory(&directory)?;
            let scripts = load(&directory)?;
            let original = scripts.iter().find(|(existing, _)| {
                existing.name == parsed.name && existing.namespace == parsed.namespace
            });
            let id = if args["id"].is_string() {
                let id = file_id(args)?;
                regular_metadata(&directory.join(id))?;
                id.into()
            } else if let Some((existing, _)) = original {
                // Only the confirmed install or editor flow can replace an existing identity.
                existing.id.clone()
            } else {
                new_id(&directory, &parsed.name)
            };
            parsed.enabled = scripts
                .iter()
                .find(|(existing, _)| existing.id.eq_ignore_ascii_case(&id))
                .is_none_or(|(script, _)| script.enabled);
            atomic_script(&directory, &id, text.trim_start_matches('\u{feff}'))?;
            parsed.id = id;
            drop(owner);
            let warnings = refresh_dependencies(&directory, &parsed);
            let mut result = serde_json::to_value(parsed)?;
            result["warnings"] = json!(warnings);
            Ok(result)
        }
        "toggle" => {
            let id = file_id(args)?;
            let enabled = args["enabled"]
                .as_bool()
                .ok_or_else(|| invalid("缺少启用状态"))?;
            let _owner = lock_directory(&directory)?;
            regular_metadata(&directory.join(id))?;
            change_enabled(&directory, id, enabled)?;
            Ok(Value::Null)
        }
        "delete" => {
            let id = file_id(args)?;
            let _owner = lock_directory(&directory)?;
            let path = directory.join(id);
            regular_metadata(&path)?;
            recycle(&path)?;
            change_enabled(&directory, id, true)?;
            if let Err(error) = fs::remove_file(values_path(&directory, id)) {
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
            Ok(Value::Null)
        }
        _ => Err(invalid("不支持的脚本操作")),
    }
}

fn recycle(path: &Path) -> io::Result<()> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT;
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result == 0 && !operation.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "无法将脚本移到回收站（{result}）"
        )))
    }
}

fn values_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(".values").join(format!("{id}.json"))
}

const SCRIPT_WRAPPER: &str = r#"
((token, replyToken, meta, script) => {
    "use strict";
    if (!/^https?:$/.test(location.protocol) || (meta.noFrames && window !== window.top)) return;
    const match = Function.call.bind(RegExp.prototype.exec);
    const compile = rules => rules.flatMap(({source, flags}) => {
        try { return [new RegExp(source, flags)]; } catch (_) { return []; }
    });
    const includes = compile(meta.includes), excludes = compile(meta.excludes);
    const applies = () => {
        const href = location.href;
        for (let i = 0; i < excludes.length; i++) if (match(excludes[i], href)) return false;
        if (!meta.includes.length) return true;
        for (let i = 0; i < includes.length; i++) if (match(includes[i], href)) return true;
        return false;
    };
    if (!applies()) return;

    const wv = window.chrome?.webview, post = wv?.postMessage.bind(wv);
    const clone = JSON.parse, stringify = JSON.stringify;
    const own = Function.call.bind(Object.prototype.hasOwnProperty);
    const data = Object.assign(Object.create(null), meta.values);
    const commands = new Map();
    const xhrs = new Map();
    const take = Function.call.bind(Map.prototype.get), remove = Function.call.bind(Map.prototype.delete);
    const remember = Function.call.bind(Map.prototype.set);
    const create = Object.create, utf8 = TextDecoder, bytesType = Uint8Array;
    const decode = Function.call.bind(TextDecoder.prototype.decode);
    const codeUnit = Function.call.bind(String.prototype.charCodeAt);
    const bufferOf = Function.call.bind(Object.getOwnPropertyDescriptor(
        Object.getPrototypeOf(Uint8Array.prototype), "buffer").get);
    const toBytes = atob.bind(window), BrowserBlob = Blob, Parser = DOMParser;
    const parseDocument = Function.call.bind(DOMParser.prototype.parseFromString);
    const scheduleCallback = setTimeout.bind(window);
    const newId = crypto.getRandomValues.bind(crypto);
    const BrowserURL = URL, entries = Object.entries, string = String;
    const apply = Reflect.apply, BrowserPromise = Promise;
    const queryParams = URLSearchParams, toQuery = Function.call.bind(URLSearchParams.prototype.toString);
    const setHas = Function.call.bind(Set.prototype.has);
    const encoder = new TextEncoder();
    const encode = encoder.encode.bind(encoder);
    const iterator = Symbol.iterator;
    const blobParts = value => ({
        __proto__: null,
        [iterator]() {
            let done = false;
            return {
                __proto__: null,
                next() {
                    if (done) return {__proto__: null, done: true};
                    done = true;
                    return {__proto__: null, done: false, value};
                },
            };
        },
    });
    const HEX = "0123456789abcdef";
    const declared = new Set(meta.grants);
    const send = (type, payload) => {
        if (window !== window.top) return;
        post?.({us: token, script: meta.id, type, ...payload});
    };
    const authorized = (api, alternate) => setHas(declared, api) || setHas(declared, alternate);
    const copy = value => value === undefined ? undefined : clone(stringify(value));
    const info = {script: {
        name: meta.name, namespace: meta.namespace, description: meta.description,
        version: meta.version, 'run-at': meta.runAt, matches: meta.matchRules,
        includes: meta.includeRules, excludes: meta.excludeRules, grant: meta.grants,
        resources: Object.keys(meta.resources).map(name => ({name})),
    }, scriptHandler: "TrayChrome", scriptMetaStr: meta.raw, version: "1.0"};

    function getValue(key, otherwise) {
        return own(data, key) ? copy(data[key]) : otherwise;
    }
    function removeValue(key) {
        key = String(key);
        delete data[key];
        if (authorized("GM_deleteValue", "GM.deleteValue")) send("deleteValue", {key});
    }
    function setValue(key, value) {
        key = String(key);
        if (value === undefined) return removeValue(key);
        data[key] = copy(value);
        if (authorized("GM_setValue", "GM.setValue")) send("setValue", {key, value: data[key]});
    }
    function append(node, parent) {
        if (parent) parent.appendChild(node);
        else document.addEventListener("DOMContentLoaded", () => {
            (document.head || document.documentElement).appendChild(node);
        }, {once: true});
        return node;
    }
    function addStyle(css) {
        const sheet = document.createElement("style");
        sheet.textContent = String(css);
        return append(sheet, document.head || document.documentElement);
    }
    function addElement(parent, tag, attributes) {
        if (typeof parent === "string") [parent, tag, attributes] = [null, parent, tag];
        const element = document.createElement(tag);
        Object.entries(attributes || {}).forEach(([name, value]) => {
            if (name === "textContent") element.textContent = value;
            else element.setAttribute(name, value);
        });
        return append(element, parent || document.body || document.head || document.documentElement);
    }
    function nativeAction(type, fields) {
        if (!post || !meta.requestKey || !applies()) return;
        const packet = create(null);
        packet.us = token; packet.script = meta.id; packet.type = type; packet.key = meta.requestKey;
        for (const field of fields) packet[field[0]] = field[1];
        const serialized = stringify(packet);
        if (encode(stringify(serialized)).length <= meta.httpLimit) post(serialized);
    }
    const openInTab = (url, options) => {
        const target = new BrowserURL(string(url), location.href);
        if (!/^https?:$/.test(target.protocol)) throw new Error("Only HTTP(S) URLs can be opened");
        const active = typeof options === "boolean" ? !options : !!options?.active;
        if (authorized("GM_openInTab", "GM.openInTab")) {
            nativeAction("openTab", [["url", target.href], ["active", active]]);
        }
        return {close() {}, closed: false};
    };
    const setClipboard = text => {
        if (authorized("GM_setClipboard", "GM.setClipboard")) {
            nativeAction("clipboard", [["text", string(text)]]);
        }
    };
    const notification = (text, title) => {
        const options = typeof text === "object" && text ? text : {text, title};
        if (authorized("GM_notification", "GM.notification")) {
            nativeAction("notify", [["title", string(options.title || meta.name)], ["text", string(options.text || "")]]);
        }
    };
    function registerMenuCommand(caption, callback) {
        if (typeof callback !== "function") throw new TypeError("Menu callback must be a function");
        const bytes = crypto.getRandomValues(new Uint8Array(16));
        const id = Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
        if (authorized("GM_registerMenuCommand", "GM.registerMenuCommand")) {
            commands.set(id, callback);
            send("menu", {id, caption: String(caption)});
        }
        return id;
    }
    function unregisterMenuCommand(id) {
        if (commands.delete(id)) send("unmenu", {id});
    }
    function xhrMessage(type, id, fields) {
        const packet = create(null);
        packet.us = token; packet.script = meta.id; packet.id = id;
        packet.type = type; packet.key = meta.requestKey;
        if (fields) {
            packet.method = fields.method; packet.url = fields.url; packet.headers = fields.headers;
            packet.data = fields.data; packet.timeout = fields.timeout; packet.anonymous = fields.anonymous;
        }
        if (!post || !meta.requestKey || !applies())
            throw new Error("当前页面无权发送用户脚本请求");
        const serialized = stringify(packet);
        if (encode(stringify(serialized)).length > meta.httpLimit)
            throw new Error("HTTP 请求过大");
        post(serialized);
    }
    function xhr(details = {}) {
        const random = newId(new bytesType(16));
        let id = "";
        for (let i = 0; i < random.length; i++) id += HEX[random[i] >> 4] + HEX[random[i] & 15];
        const fire = (event, result) => {
            const callback = own(details, event) ? details[event] : undefined;
            if (typeof callback === "function") {
                try { apply(callback, details, [result]); } catch (error) { console.error(error); }
            }
        };
        const failure = error => ({__proto__: null, error, status: 0, statusText: "", readyState: 4,
            responseHeaders: "", finalUrl: details.url, context: details.context});
        const finish = message => {
            if (own(message, "error")) {
                const result = failure(message.error);
                fire(message.timeout ? "ontimeout" : "onerror", result);
                fire("onloadend", result);
                return;
            }
            const raw = toBytes(message.base64);
            const bytes = new bytesType(raw.length);
            for (let i = 0; i < raw.length; i++) bytes[i] = codeUnit(raw, i);
            const contentType = details.overrideMimeType || message.contentType || "";
            const result = {__proto__: null, status: message.status, statusText: message.statusText,
                responseHeaders: message.headers, finalUrl: message.finalUrl,
                readyState: 4, context: details.context};
            const responseType = details.responseType || "";
            if (responseType === "arraybuffer") result.response = bufferOf(bytes);
            else if (responseType === "blob") result.response = new BrowserBlob(blobParts(bytes), {__proto__: null, type: contentType});
            else {
                const charset = match(/charset\s*=\s*["']?([\w-]+)/i, contentType)?.[1];
                let decoder;
                try { decoder = new utf8(charset); } catch (_) { decoder = new utf8(); }
                result.responseText = decode(decoder, bytes);
                result.response = result.responseText;
                const xml = match(/xml/i, contentType);
                if (xml) result.responseXML = parseDocument(new Parser(), result.responseText, "text/xml");
                if (responseType === "json") {
                    try { result.response = clone(result.responseText); } catch (_) { result.response = undefined; }
                } else if (responseType === "document") {
                    result.response = result.responseXML || parseDocument(new Parser(), result.responseText, "text/html");
                }
            }
            fire("onreadystatechange", result);
            fire("onload", result);
            fire("onloadend", result);
        };
        remember(xhrs, id, finish);
        try {
            if (!authorized("GM_xmlhttpRequest", "GM.xmlHttpRequest"))
                throw new Error("脚本未声明 @grant GM_xmlhttpRequest");
            if (details.url == null || details.url === "") throw new Error("请求地址不能为空");
            const headers = create(null);
            const headersList = entries(details.headers || create(null));
            for (let i = 0; i < headersList.length; i++) {
                const item = headersList[i];
                headers[item[0]] = string(item[1]);
            }
            let data = details.data;
            if (data instanceof queryParams) data = toQuery(data);
            else if (data != null && typeof data !== "string") data = stringify(data);
            xhrMessage("xhr", id, {
                method: String(details.method || "GET").toUpperCase(),
                url: new BrowserURL(String(details.url), location.href).href, headers,
                data: data ?? null, timeout: Math.trunc(Number(details.timeout) || 0), anonymous: !!details.anonymous,
            });
        } catch (error) {
            scheduleCallback(() => {
                if (remove(xhrs, id)) finish({error: String(error.message || error)});
            }, 0);
        }
        return {abort() {
            if (!remove(xhrs, id)) return;
            try { xhrMessage("xhrAbort", id); } catch (_) {}
            const result = failure("请求已取消");
            fire("onabort", result);
            fire("onloadend", result);
        }};
    }
    function xhrPromise(details = {}) {
        let request;
        const result = new BrowserPromise((resolve, reject) => {
            function settle(name, target) {
                const callback = own(details, name) ? details[name] : undefined;
                return response => {
                    try {
                        if (typeof callback === "function") apply(callback, details, [response]);
                    } finally { target(response); }
                };
            }
            request = xhr({...details, onload: settle("onload", resolve), onerror: settle("onerror", reject),
                ontimeout: settle("ontimeout", reject), onabort: settle("onabort", reject)});
        });
        result.abort = () => request.abort();
        return result;
    }
    wv?.addEventListener("message", event => {
        if (!event.isTrusted || event.data?.us !== replyToken || event.data?.type !== "menu") return;
        commands.get(event.data.id)?.();
    });
    const resource = name => own(meta.resources, name) ? meta.resources[name] : null;
    const getResourceURL = name => {
        const item = resource(name);
        return item ? "data:" + item.mime + ";base64," + item.base64 : null;
    };
    const getResourceText = name => {
        const item = resource(name);
        if (!item) return null;
        return new TextDecoder().decode(Uint8Array.from(atob(item.base64), c => c.charCodeAt(0)));
    };
    const values = () => Object.keys(data);
    const log = (...args) => console.log("[" + meta.name + "]", ...args);
    const promised = fn => async (...args) => fn(...args);
    const gm = {
        info,
        xmlHttpRequest: xhrPromise,
        addStyle: promised(addStyle), addElement: promised(addElement),
        getValue: promised(getValue), setValue: promised(setValue), deleteValue: promised(removeValue), listValues: promised(values),
        openInTab: promised(openInTab), setClipboard: promised(setClipboard), notification: promised(notification),
        registerMenuCommand: promised(registerMenuCommand), unregisterMenuCommand: promised(unregisterMenuCommand),
        getResourceText: promised(getResourceText), getResourceURL: promised(getResourceURL), getResourceUrl: promised(getResourceURL), log,
    };
    const run = () => {
        try {
            script.call(window, info, gm, window, addStyle, addElement, getValue, setValue, removeValue, values,
                openInTab, setClipboard, notification, registerMenuCommand, unregisterMenuCommand, getResourceText, getResourceURL, log, xhr);
        } catch (error) { console.error("[TrayChrome 用户脚本] " + meta.name, error); }
    };
    const schedule = () => (meta.runAt === "document-idle" ? setTimeout(run, 0) : run());
    if (meta.runAt === "document-start") run();
    else if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", schedule, {once: true});
    else schedule();
    return meta.requestKey ? function receiveHttp(id, payload) {
        const finish = take(xhrs, id);
        if (remove(xhrs, id)) finish(clone(payload));
    } : undefined;
})
"#;

#[derive(Clone)]
struct ScriptAccess {
    request_key: String,
    receiver: String,
}

impl ScriptAccess {
    fn new() -> Result<Self> {
        let mut random = [0_u8; 32];
        unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok()? };
        let (request, receiver) = random.split_at(16);
        Ok(Self {
            request_key: format!("{:032x}", u128::from_be_bytes(request.try_into().unwrap())),
            receiver: format!(
                "__trayChromeHttp_{:032x}",
                u128::from_be_bytes(receiver.try_into().unwrap())
            ),
        })
    }
}

type ScriptKeys = RefCell<BTreeMap<String, ScriptAccess>>;

fn build_documents(
    directory: &Path,
    token: &str,
    reply_token: &str,
    keys: &ScriptKeys,
) -> Vec<String> {
    load(directory).unwrap_or_default().into_iter().filter(|(script, _)| script.enabled).map(|(script, code)| {
        let includes = script.matches.iter().map(|rule| match_pattern(rule))
            .chain(script.includes.iter().map(|rule| include_pattern(rule))).collect::<Vec<_>>();
        let excludes = script.exclude_matches.iter().map(|rule| match_pattern(rule))
            .chain(script.excludes.iter().map(|rule| include_pattern(rule))).collect::<Vec<_>>();
        let values: Map<String, Value> = read_json(&values_path(directory, &script.id)).unwrap_or_default();
        let cache: Cache = read_json(&cache_path(directory, &script.id)).unwrap_or_default();
        let resources: BTreeMap<_, _> = script.resources.iter().filter_map(|(name, url)| cache.resources.get(url).map(|res| (name, res))).collect();
        let mut keys = keys.borrow_mut();
        let access = if script.grants.iter().any(|grant| matches!(grant.as_str(),
            "GM_xmlhttpRequest" | "GM.xmlHttpRequest" | "GM_openInTab" | "GM.openInTab"
            | "GM_setClipboard" | "GM.setClipboard" | "GM_notification" | "GM.notification")) {
            keys.get(&script.id).cloned().or_else(|| {
                let access = ScriptAccess::new().ok()?;
                keys.insert(script.id.clone(), access.clone());
                Some(access)
            })
        } else {
            None
        };
        let metadata = json!({
            "id": script.id, "name": script.name, "namespace": script.namespace,
            "version": script.version, "description": script.description, "runAt": script.run_at,
            "noFrames": script.no_frames, "includes": includes, "excludes": excludes,
            "matchRules": script.matches, "includeRules": script.includes, "excludeRules": script.excludes,
            "grants": script.grants, "values": values, "resources": resources, "raw": script.meta, "requestKey": access.as_ref().map(|access| &access.request_key), "httpLimit": MAX_VALUES,
        });
        // A random global lexical binding is scoped to this document and is absent from window.
        let receiver = access.as_ref().map_or_else(String::new, |access| format!("const {} = ", access.receiver));
        let mut output = format!("{receiver}{SCRIPT_WRAPPER}({},{},{metadata},function(GM_info,GM,unsafeWindow,GM_addStyle,GM_addElement,GM_getValue,GM_setValue,GM_deleteValue,GM_listValues,GM_openInTab,GM_setClipboard,GM_notification,GM_registerMenuCommand,GM_unregisterMenuCommand,GM_getResourceText,GM_getResourceURL,GM_log,GM_xmlhttpRequest){{\n", json!(token), json!(reply_token));
        for url in script.requires {
            if let Some(dependency) = cache.requires.get(&url) {
                output.push_str(dependency.trim_start_matches('\u{feff}'));
                output.push_str("\n;\n");
            }
        }
        output.push_str(&code);
        output.push_str("\n});");
        output
    }).collect()
}

type Ready = Box<dyn FnOnce(&ICoreWebView2)>;
type Fingerprint = Vec<(PathBuf, u64, u64)>;

pub(crate) struct Watch {
    stop: mpsc::Sender<()>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

pub(crate) fn watch(root: &Path, hwnd: HWND, message: u32) -> io::Result<Watch> {
    let directory = scripts_directory(root);
    let hwnd = hwnd.0 as usize;
    let (stop, stopped) = mpsc::channel();
    thread::Builder::new()
        .name("traychrome-userscripts".into())
        .spawn(move || {
            let mut last = fingerprint(&directory);
            while stopped.recv_timeout(Duration::from_millis(650))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                let next = fingerprint(&directory);
                if next != last {
                    last = next;
                    let posted = unsafe {
                        PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(0), LPARAM(0))
                    };
                    if posted.is_err() {
                        break;
                    }
                }
            }
        })?;
    Ok(Watch { stop })
}

#[derive(Default)]
struct Registration {
    installed: Vec<(String, String)>,
    queued: Option<Vec<String>>,
    running: bool,
    ready: Vec<Ready>,
}

#[derive(Clone)]
pub(crate) struct Runtime {
    hwnd: HWND,
    directory: PathBuf,
    token: String,
    reply_token: String,
    registration: Rc<RefCell<Registration>>,
    known_files: Rc<RefCell<Option<Fingerprint>>>,
    keys: Rc<ScriptKeys>,
    http: Rc<http::Context>,
}

impl Runtime {
    pub(crate) fn cancel_requests(&self) {
        self.http.close_tab();
    }

    pub(crate) unsafe fn prepare(
        &self,
        view: &ICoreWebView2,
        ready: impl FnOnce(&ICoreWebView2) + 'static,
    ) -> Result<()> {
        let fingerprint = fingerprint(&self.directory);
        let changed = self.known_files.borrow().as_ref() != Some(&fingerprint);
        let mut status = self.registration.borrow_mut();
        if !changed && !status.running {
            drop(status);
            ready(view);
            return Ok(());
        }
        status.ready.push(Box::new(ready));
        if changed {
            status.queued = Some(build_documents(
                &self.directory,
                &self.token,
                &self.reply_token,
                &self.keys,
            ));
            *self.known_files.borrow_mut() = Some(fingerprint);
        }
        drop(status);
        reconcile(view, self.registration.clone());
        Ok(())
    }
}

fn fingerprint(directory: &Path) -> Fingerprint {
    let mut files = Vec::new();
    for (directory, root) in [
        (directory, true),
        (&directory.join(".values"), false),
        (&directory.join(".cache-rust"), false),
    ] {
        if let Ok(entries) = fs::read_dir(directory) {
            for item in entries.flatten() {
                let Some(name) = item.file_name().into_string().ok() else {
                    continue;
                };
                if (root && name != ".state.json" && !valid_id(&name))
                    || (!root && !name.ends_with(".json"))
                {
                    continue;
                }
                if let Ok(meta) = regular_metadata(&item.path()) {
                    files.push((item.path(), meta.last_write_time(), meta.len()));
                }
            }
        }
    }
    files.sort_unstable();
    files
}
unsafe fn reconcile(view: &ICoreWebView2, state: Rc<RefCell<Registration>>) {
    let mut current = state.borrow_mut();
    if current.running {
        return;
    }
    let install = current.queued.take().filter(|next| {
        next.iter()
            .ne(current.installed.iter().map(|(text, _)| text))
    });
    if let Some(next) = install {
        let mut old = std::mem::take(&mut current.installed);
        let mut additions = Vec::new();
        for code in next {
            if let Some(index) = old.iter().position(|(text, _)| *text == code) {
                current.installed.push(old.remove(index));
            } else {
                additions.push(code);
            }
        }
        for (_, id) in old {
            let _ = view.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id));
        }
        current.running = true;
        drop(current);
        register_next(view, state, additions.into_iter());
    } else {
        let ready = std::mem::take(&mut current.ready);
        drop(current);
        for callback in ready {
            callback(view);
        }
    }
}

unsafe fn register_next(
    view: &ICoreWebView2,
    state: Rc<RefCell<Registration>>,
    mut pending: std::vec::IntoIter<String>,
) {
    loop {
        let Some(code) = pending.next() else {
            state.borrow_mut().running = false;
            reconcile(view, state);
            return;
        };
        let pending_cell = Rc::new(RefCell::new(Some(pending)));
        let copy_pending = pending_cell.clone();
        let next_view = view.clone();
        let next_state = state.clone();
        let script = HSTRING::from(&code);
        let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
            move |result, id| {
                if result.is_ok() && !id.is_empty() {
                    next_state.borrow_mut().installed.push((code, id));
                }
                if let Some(pending) = copy_pending.borrow_mut().take() {
                    register_next(&next_view, next_state, pending);
                }
                Ok(())
            },
        ));
        if view
            .AddScriptToExecuteOnDocumentCreated(&script, &handler)
            .is_ok()
        {
            return;
        }
        let Some(remaining) = pending_cell.borrow_mut().take() else {
            return;
        };
        pending = remaining;
    }
}

#[derive(Clone)]
struct MenuCommand {
    id: String,
    name: String,
    caption: String,
}

type ExtraMenu = Box<
    dyn Fn(
        &ICoreWebView2,
        &ICoreWebView2Environment9,
        &ICoreWebView2ContextMenuItemCollection,
        &ICoreWebView2ContextMenuItemCollection,
    ) -> Result<()>,
>;

pub(crate) unsafe fn attach(
    view: &ICoreWebView2,
    root: PathBuf,
    hwnd: HWND,
    on_install: Box<dyn Fn(String)>,
    on_manage: Box<dyn Fn()>,
    extra_menu: ExtraMenu,
) -> Result<Runtime> {
    let token = format!("{:?}", CoCreateGuid()?);
    let reply_token = format!("{:?}", CoCreateGuid()?);
    let runtime = Runtime {
        hwnd,
        directory: scripts_directory(&root),
        token: token.clone(),
        reply_token: reply_token.clone(),
        registration: Rc::new(RefCell::new(Registration::default())),
        known_files: Rc::new(RefCell::new(None)),
        keys: Rc::default(),
        http: Rc::new(http::Context::new(view, hwnd)?),
    };
    let on_navigation_http = runtime.http.clone();
    let menu = Rc::new(RefCell::new(Vec::<MenuCommand>::new()));
    let on_navigation_menu = menu.clone();
    view.Settings()?.SetIsWebMessageEnabled(true)?;
    view.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(move |_, args| {
            on_navigation_menu.borrow_mut().clear();
            let Some(args) = args else { return Ok(()) };
            let mut url = PWSTR::null();
            args.Uri(&mut url)?;
            let url = CoTaskMemPWSTR::from(url).to_string();
            if is_http_url(&url)
                && url
                    .split(['?', '#'])
                    .next()
                    .is_some_and(|path| path.to_ascii_lowercase().ends_with(".user.js"))
            {
                args.SetCancel(true)?;
                on_install(url);
            } else {
                on_navigation_http.navigate();
            }
            Ok(())
        })),
        &mut 0,
    )?;

    let message_runtime = runtime.clone();
    let message_menu = menu.clone();
    view.add_WebMessageReceived(
        &WebMessageReceivedEventHandler::create(Box::new(move |view, args| {
            if let (Some(view), Some(args)) = (view, args) {
                let _ = accept_message(
                    http::Document::Top(view),
                    &args,
                    &message_runtime,
                    Some(&message_menu),
                    &message_runtime.http,
                );
            }
            Ok(())
        })),
        &mut 0,
    )?;

    if let Ok(view4) = view.cast::<ICoreWebView2_4>() {
        let frame_runtime = runtime.clone();
        view4.add_FrameCreated(
            &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    attach_frame(&args.Frame()?, &frame_runtime)?;
                }
                Ok(())
            })),
            &mut 0,
        )?;
    }

    if let (Ok(view2), Ok(view11)) = (
        view.cast::<ICoreWebView2_2>(),
        view.cast::<ICoreWebView2_11>(),
    ) {
        if let Ok(environment) = view2.Environment()?.cast::<ICoreWebView2Environment9>() {
            attach_menu(
                &view11,
                environment,
                menu,
                reply_token,
                Rc::from(on_manage),
                extra_menu,
            )?;
        }
    }
    Ok(runtime)
}

unsafe fn accept_message(
    document: http::Document,
    args: &ICoreWebView2WebMessageReceivedEventArgs,
    runtime: &Runtime,
    menu: Option<&RefCell<Vec<MenuCommand>>>,
    http: &Rc<http::Context>,
) -> Result<()> {
    let directory = &runtime.directory;
    let token = runtime.token.as_str();
    let mut origin = PWSTR::null();
    args.Source(&mut origin)?;
    let origin = CoTaskMemPWSTR::from(origin).to_string();
    if !is_http_url(&origin) {
        return Ok(());
    }
    if let http::Document::Top(view) = &document {
        let mut current = PWSTR::null();
        view.Source(&mut current)?;
        if CoTaskMemPWSTR::from(current).to_string() != origin {
            return Ok(());
        }
    }
    let mut message = PWSTR::null();
    args.WebMessageAsJson(&mut message)?;
    let message = CoTaskMemPWSTR::from(message).to_string();
    if message.len() > MAX_VALUES || !message.contains(token) {
        return Ok(());
    }
    let Ok(mut message) = serde_json::from_str::<Value>(&message) else {
        return Ok(());
    };
    let string_packet = message.is_string();
    if let Some(text) = message.as_str() {
        let Ok(parsed) = serde_json::from_str(text) else {
            return Ok(());
        };
        message = parsed;
    }
    if message["us"].as_str() != Some(token) {
        return Ok(());
    }
    let Some(id) = message["script"].as_str().filter(|id| valid_id(id)) else {
        return Ok(());
    };
    let Ok(code) = read_text(&directory.join(id), MAX_SCRIPT) else {
        return Ok(());
    };
    let Ok(script) = parse(&code, id) else {
        return Ok(());
    };
    let Ok(state) = read_json::<Disabled>(&directory.join(".state.json")) else {
        return Ok(());
    };
    if state
        .disabled
        .iter()
        .any(|file| file.eq_ignore_ascii_case(id))
    {
        return Ok(());
    }
    let kind = message["type"].as_str().unwrap_or_default();
    let grants = match kind {
        "setValue" => ["GM_setValue", "GM.setValue"],
        "deleteValue" => ["GM_deleteValue", "GM.deleteValue"],
        "menu" | "unmenu" => ["GM_registerMenuCommand", "GM.registerMenuCommand"],
        "xhr" | "xhrAbort" if string_packet => ["GM_xmlhttpRequest", "GM.xmlHttpRequest"],
        "openTab" if string_packet => ["GM_openInTab", "GM.openInTab"],
        "clipboard" if string_packet => ["GM_setClipboard", "GM.setClipboard"],
        "notify" if string_packet => ["GM_notification", "GM.notification"],
        _ => return Ok(()),
    };
    if !script
        .grants
        .iter()
        .any(|name| grants.contains(&name.as_str()))
    {
        return Ok(());
    }
    if matches!(
        kind,
        "xhr" | "xhrAbort" | "openTab" | "clipboard" | "notify"
    ) {
        if script.no_frames && matches!(document, http::Document::Frame(_)) {
            return Ok(());
        }
        let Some(key) = message["key"].as_str() else {
            return Ok(());
        };
        let Some(access) = runtime
            .keys
            .borrow()
            .get(&script.id)
            .filter(|access| access.request_key == key)
            .cloned()
        else {
            return Ok(());
        };
        if !matches!(kind, "xhr" | "xhrAbort") {
            if let Some(action) = native::Action::parse(kind, &message) {
                if script_matches(&script, &origin) {
                    native::queue(runtime.hwnd, action)?;
                }
            }
            return Ok(());
        }
        let Some(request_id) = message["id"]
            .as_str()
            .filter(|id| id.len() == 32 && id.bytes().all(|ch| ch.is_ascii_hexdigit()))
        else {
            return Ok(());
        };
        if kind == "xhrAbort" {
            http::abort(http, &script.id, request_id);
        } else if script_matches(&script, &origin) {
            http::start(
                http.clone(),
                document,
                script,
                &origin,
                &message,
                request_id,
                &access.receiver,
            );
        } else {
            http::source_mismatch(&document, &access.receiver, request_id);
        }
    } else if let Some(menu) = menu {
        accept_document_message(directory, script, menu, kind, &message);
    }
    Ok(())
}

fn accept_document_message(
    directory: &Path,
    script: Script,
    menu: &RefCell<Vec<MenuCommand>>,
    kind: &str,
    message: &Value,
) {
    if matches!(kind, "setValue" | "deleteValue") {
        let Some(key) = message["key"].as_str().filter(|key| key.len() <= 1024) else {
            return;
        };
        let directory_values = directory.join(".values");
        if ensure_directory(&directory_values).is_err() {
            return;
        }
        let _ = update_json(
            &values_path(directory, &script.id),
            |state: &mut Map<String, Value>| {
                if kind == "deleteValue" {
                    state.remove(key);
                } else {
                    state.insert(key.into(), message["value"].clone());
                    if serde_json::to_vec(state)?.len() > MAX_VALUES {
                        return Err(invalid("用户脚本存储超过大小限制"));
                    }
                }
                Ok(())
            },
        );
    } else {
        let Some(id) = message["id"]
            .as_str()
            .filter(|id| id.len() == 32 && id.bytes().all(|ch| ch.is_ascii_hexdigit()))
        else {
            return;
        };
        let mut menu = menu.borrow_mut();
        menu.retain(|command| command.id != id);
        if let Some(caption) = message["caption"]
            .as_str()
            .filter(|_| kind == "menu" && menu.len() < 32)
        {
            let caption = caption
                .chars()
                .filter(|ch| !ch.is_control())
                .take(100)
                .collect();
            menu.push(MenuCommand {
                id: id.into(),
                name: script.name,
                caption,
            });
        }
    }
}

unsafe fn attach_frame(frame: &ICoreWebView2Frame, runtime: &Runtime) -> Result<()> {
    let Ok(frame2) = frame.cast::<ICoreWebView2Frame2>() else {
        return Ok(());
    };
    let context = Rc::new(runtime.http.frame());
    let on_navigation = context.clone();
    let on_destroyed = context.clone();
    frame2.add_NavigationStarting(
        &FrameNavigationStartingEventHandler::create(Box::new(move |_, _| {
            on_navigation.navigate();
            Ok(())
        })),
        &mut 0,
    )?;
    frame.add_Destroyed(
        &FrameDestroyedEventHandler::create(Box::new(move |_, _| {
            on_destroyed.navigate();
            Ok(())
        })),
        &mut 0,
    )?;

    let frame_runtime = runtime.clone();
    frame2.add_WebMessageReceived(
        &FrameWebMessageReceivedEventHandler::create(Box::new(move |frame, args| {
            if let (Some(frame), Some(args)) = (frame, args) {
                let _ = accept_message(
                    http::Document::Frame(frame.cast()?),
                    &args,
                    &frame_runtime,
                    None,
                    &context,
                );
            }
            Ok(())
        })),
        &mut 0,
    )?;

    if let Ok(frame7) = frame.cast::<ICoreWebView2Frame7>() {
        let frame_runtime = runtime.clone();
        frame7.add_FrameCreated(
            &FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    attach_frame(&args.Frame()?, &frame_runtime)?;
                }
                Ok(())
            })),
            &mut 0,
        )?;
    }
    Ok(())
}

fn script_matches(script: &Script, url: &str) -> bool {
    let matches = |rule: Pattern| {
        regex::RegexBuilder::new(&rule.source)
            .case_insensitive(rule.flags.contains('i'))
            .build()
            .map(|pattern| pattern.is_match(url))
    };
    let includes = script
        .matches
        .iter()
        .map(|rule| match_pattern(rule))
        .chain(script.includes.iter().map(|rule| include_pattern(rule)));
    let excludes = script
        .exclude_matches
        .iter()
        .map(|rule| match_pattern(rule))
        .chain(script.excludes.iter().map(|rule| include_pattern(rule)));
    !excludes
        .map(matches)
        .any(|excluded| excluded.unwrap_or(true))
        && ((script.matches.is_empty() && script.includes.is_empty())
            || includes
                .map(matches)
                .any(|included| included.unwrap_or(false)))
}

unsafe fn attach_menu(
    view: &ICoreWebView2_11,
    environment: ICoreWebView2Environment9,
    commands: Rc<RefCell<Vec<MenuCommand>>>,
    token: String,
    on_manage: Rc<dyn Fn()>,
    extra_menu: ExtraMenu,
) -> Result<()> {
    let callback = ContextMenuRequestedEventHandler::create(Box::new(move |view, args| {
        let (Some(view), Some(args)) = (view, args) else {
            return Ok(());
        };
        if crate::privacy::locked() {
            return args.SetHandled(true);
        }
        let items = args.MenuItems()?;
        let options = environment.CreateContextMenuItem(
            w!("Tray Chrome 选项"),
            None,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU,
        )?;
        let manage = environment.CreateContextMenuItem(
            w!("管理脚本…"),
            None,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
        )?;
        let manage_callback = on_manage.clone();
        let on_chosen = CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
            manage_callback();
            Ok(())
        }));
        manage.add_CustomItemSelected(&on_chosen, &mut 0)?;
        let children = options.Children()?;
        children.InsertValueAtIndex(0, &manage)?;
        items.InsertValueAtIndex(0, &options)?;
        extra_menu(&view, &environment, &children, &items)?;
        let commands = commands.borrow().clone();
        if !commands.is_empty() {
            let entry = environment.CreateContextMenuItem(
                w!("脚本命令"),
                None,
                COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU,
            )?;
            let children = entry.Children()?;
            for (index, command) in commands.into_iter().enumerate() {
                let label = HSTRING::from(
                    format!("{}：{}", command.name, command.caption).replace('&', "&&"),
                );
                let item = environment.CreateContextMenuItem(
                    &label,
                    None,
                    COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
                )?;
                let message = HSTRING::from(
                    json!({"us": token, "type": "menu", "id": command.id}).to_string(),
                );
                let response = view.clone();
                let on_selected = CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                    response.PostWebMessageAsJson(&message)
                }));
                item.add_CustomItemSelected(&on_selected, &mut 0)?;
                children.InsertValueAtIndex(index as u32, &item)?;
            }
            let mut count = 0;
            items.Count(&mut count)?;
            items.InsertValueAtIndex(count, &entry)?;
        }
        Ok(())
    }));
    view.add_ContextMenuRequested(&callback, &mut 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_metadata_and_generates_matching_rules() {
        let code = "// ==UserScript==\n// @name Example\n// @name:zh-CN 测试\n// @match *://*.example.com/*\n// @exclude /private/i\n// @run-at document-start\n// @noframes\n// @grant GM_setValue\n// ==/UserScript==\n";
        let script = parse(code, "Example.user.js").unwrap();
        assert_eq!(script.name, "测试");
        assert_eq!(script.run_at, "document-start");
        assert!(script.no_frames);
        assert_eq!(script.grants, ["GM_setValue"]);
        assert_eq!(
            match_pattern(&script.matches[0]).source,
            r"^https?://(?:[^/]*\.)?example\.com(?::\d+)?/.*(?:#.*)?$"
        );
        assert_eq!(include_pattern(&script.excludes[0]).flags, "i");
        assert!(parse("alert(1)", "no.user.js").is_err());
    }

    #[test]
    fn updates_existing_script_without_reenabling_it() {
        let tmp = std::env::temp_dir().join(format!(
            "traychrome-script-tests-{}-{:?}",
            std::process::id(),
            unsafe { CoCreateGuid().unwrap() }
        ));
        let text = TEMPLATE.replace("新脚本", "C# 兼容");
        let saved = handle(&tmp, "save", &json!({"text":text})).unwrap();
        let id = saved["id"].as_str().unwrap();
        handle(&tmp, "toggle", &json!({"id":id,"enabled":false})).unwrap();
        let updated = text.replace("0.1", "0.2");
        assert_eq!(
            handle(&tmp, "save", &json!({"text":updated})).unwrap()["id"],
            id
        );
        assert_eq!(
            handle(&tmp, "get", &json!({"id":id})).unwrap()["text"],
            updated
        );
        let list = handle(&tmp, "list", &Value::Null).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["enabled"], false);
        assert!(build_documents(
            &scripts_directory(&tmp),
            "private",
            "public",
            &ScriptKeys::default()
        )
        .is_empty());
        handle(&tmp, "toggle", &json!({"id":id,"enabled":true})).unwrap();
        assert_eq!(
            build_documents(
                &scripts_directory(&tmp),
                "private",
                "public",
                &ScriptKeys::default()
            )
            .len(),
            1
        );
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn managed_ids_cannot_escape_the_script_folder() {
        assert!(valid_id("测速脚本.user.js"));
        assert!(valid_id("旧文件.USER.JS"));
        for invalid in [
            "../a.user.js",
            r"..\a.user.js",
            "d:a.user.js",
            "a.user.js:stream",
            "a.js",
            "NUL.user.js",
        ] {
            assert!(!valid_id(invalid), "{invalid}");
        }
    }
}
