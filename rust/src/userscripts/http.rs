use super::*;
use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicBool, AtomicUsize},
        Arc, Mutex,
    },
};
use url::Url;
use webview2_com::{ExecuteScriptCompletedHandler, GetCookiesCompletedHandler};
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub(crate) const XHR_STEP: u32 = WM_APP + 46;
const MAX_ACTIVE: usize = 8;
const MAX_HOPS: usize = 5;
const MAX_RESPONSE: u64 = 50 * 1024 * 1024;
const MAX_HEADERS: u64 = 256 * 1024;
const DEFAULT_TIMEOUT: u64 = 30_000;
const MAX_TIMEOUT: u64 = 300_000;

static NEXT_JOB: AtomicUsize = AtomicUsize::new(1);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static COMPLETED: Mutex<Vec<(usize, usize, io::Result<Response>)>> = Mutex::new(Vec::new());

thread_local! {
    static JOBS: RefCell<BTreeMap<usize, Job>> = const { RefCell::new(BTreeMap::new()) };
}

struct Permit;

impl Permit {
    fn acquire() -> io::Result<Arc<Self>> {
        ACTIVE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < MAX_ACTIVE).then_some(count + 1)
            })
            .map_err(|_| io::Error::other("并发脚本请求过多"))?;
        Ok(Arc::new(Self))
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) enum Document {
    Top(ICoreWebView2),
    Frame(ICoreWebView2Frame2),
}

pub(super) struct Context {
    hwnd: HWND,
    settings: ICoreWebView2Settings2,
    cookies: ICoreWebView2CookieManager,
    tab: Rc<()>,
    generation: Cell<u64>,
}

impl Context {
    pub unsafe fn new(view: &ICoreWebView2, hwnd: HWND) -> Result<Self> {
        Ok(Self {
            hwnd,
            settings: view.Settings()?.cast()?,
            cookies: view.cast::<ICoreWebView2_2>()?.CookieManager()?,
            tab: Rc::default(),
            generation: Cell::new(0),
        })
    }

    pub fn frame(&self) -> Self {
        Self {
            hwnd: self.hwnd,
            settings: self.settings.clone(),
            cookies: self.cookies.clone(),
            tab: self.tab.clone(),
            generation: Cell::new(0),
        }
    }

    pub fn close_tab(&self) {
        JOBS.with(|jobs| {
            jobs.borrow_mut()
                .retain(|_, job| !Rc::ptr_eq(&self.tab, &job.context.tab));
        });
    }

    pub fn navigate(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        JOBS.with(|jobs| {
            jobs.borrow_mut()
                .retain(|_, job| !std::ptr::eq(&*job.context, self));
        });
    }
}

struct Job {
    context: Rc<Context>,
    generation: u64,
    document: Document,
    origin: Url,
    script_id: String,
    request_id: String,
    receiver: String,
    connects: Vec<String>,
    cancel: Arc<AtomicBool>,
    permit: Arc<Permit>,
    request: Request,
    hops: usize,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
struct Request {
    url: Url,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    deadline: Instant,
    anonymous: bool,
    suppress_credentials: bool,
}

struct Response {
    status: u16,
    reason: String,
    headers: String,
    content_type: String,
    location: Option<String>,
    body: Vec<u8>,
}

fn web_url(value: &str) -> io::Result<Url> {
    if !is_http_url(value) {
        return Err(invalid("仅支持 HTTP / HTTPS 请求"));
    }
    let mut url = Url::parse(value).map_err(io::Error::other)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("请求地址不支持内嵌用户名和密码"));
    }
    url.set_fragment(None);
    Ok(url)
}

fn connect_allowed(connects: &[String], url: &Url, source: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    connects.is_empty()
        || connects.iter().any(|rule| {
            let rule = rule.trim();
            if rule == "*" {
                return true;
            }
            if rule.eq_ignore_ascii_case("self") {
                return source.host_str() == Some(host);
            }
            let rule = rule.strip_prefix("*.").unwrap_or(rule);
            let Ok(rule) = url::Host::parse(rule) else {
                return false;
            };
            let rule = rule.to_string();
            host == rule
                || host
                    .strip_suffix(&rule)
                    .is_some_and(|prefix| prefix.ends_with('.'))
                || (rule == "localhost" && matches!(host, "127.0.0.1" | "[::1]"))
        })
}

fn header_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&ch))
}

fn header_value(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte >= b' ' && byte != 0x7f || byte == b'\t')
}

fn restricted_header(name: &str) -> bool {
    matches!(
        name,
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "expect"
            | "upgrade"
            | "te"
            | "trailer"
    ) || name.starts_with("proxy-")
}

impl Request {
    fn new(message: &Value, agent: String) -> io::Result<Self> {
        let url = web_url(message["url"].as_str().unwrap_or_default())?;
        let method = message["method"].as_str().unwrap_or("GET");
        if !header_token(method) || method.len() > 32 || method.eq_ignore_ascii_case("CONNECT") {
            return Err(invalid("无效的 HTTP 方法"));
        }
        let mut headers = Vec::new();
        if let Some(entries) = message["headers"].as_object() {
            for (name, value) in entries {
                let name = name.to_ascii_lowercase();
                let value = value.as_str().unwrap_or_default();
                if !header_token(&name) || !header_value(value) || restricted_header(&name) {
                    return Err(invalid("无效或受限制的 HTTP 请求头"));
                }
                headers.push((name, value.into()));
            }
        }
        if !headers.iter().any(|(name, _)| name == "user-agent") {
            headers.push(("user-agent".into(), agent));
        }
        let body = message["data"].as_str();
        if body.is_some_and(|text| text.contains('\0')) {
            return Err(invalid("正文包含不支持的 NUL 字符"));
        }
        if body.is_some() && !headers.iter().any(|(name, _)| name == "content-type") {
            headers.push(("content-type".into(), "text/plain;charset=UTF-8".into()));
        }
        let ms = message["timeout"]
            .as_u64()
            .filter(|ms| *ms > 0)
            .unwrap_or(DEFAULT_TIMEOUT)
            .min(MAX_TIMEOUT);
        Ok(Self {
            url,
            method: method.into(),
            headers,
            body: body.map(str::to_owned),
            deadline: Instant::now() + Duration::from_millis(ms),
            anonymous: message["anonymous"].as_bool().unwrap_or(false),
            suppress_credentials: false,
        })
    }

    fn redirect(&mut self, url: Url, status: u16) {
        if self.url.origin() != url.origin() {
            self.suppress_credentials = true;
            self.headers
                .retain(|(name, _)| !matches!(name.as_str(), "cookie" | "authorization"));
        }
        if (status == 303 && self.method != "HEAD")
            || (matches!(status, 301 | 302) && self.method == "POST")
        {
            self.method = "GET".into();
            self.body = None;
            self.headers
                .retain(|(name, _)| !name.starts_with("content-"));
        }
        self.url = url;
    }
}

unsafe fn reply(
    document: &Document,
    receiver: &str,
    id: &str,
    result: io::Result<(Response, Url)>,
) {
    let message = match result {
        Ok((response, url)) => json!({
            "status": response.status, "statusText": response.reason,
            "headers": response.headers, "contentType": response.content_type,
            "finalUrl": url.as_str(), "base64": base64(&response.body),
        }),
        Err(error) => {
            json!({"error":error.to_string(), "timeout":error.kind() == io::ErrorKind::TimedOut})
        }
    };
    let payload = json!(message.to_string());
    let request_id = json!(id);
    let script =
        format!("if (typeof {receiver} === 'function') {receiver}({request_id}, {payload});");
    let handler = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
    let script = HSTRING::from(script);
    match document {
        Document::Top(view) => {
            let _ = view.ExecuteScript(&script, &handler);
        }
        Document::Frame(frame) => {
            let _ = frame.ExecuteScript(&script, &handler);
        }
    }
}

pub(super) unsafe fn source_mismatch(document: &Document, receiver: &str, id: &str) {
    reply(
        document,
        receiver,
        id,
        Err(invalid("当前页面不匹配脚本的授权规则")),
    );
}

pub(super) unsafe fn start(
    context: Rc<Context>,
    document: Document,
    script: Script,
    source: &str,
    message: &Value,
    id: &str,
    receiver: &str,
) {
    let prepared = (|| -> io::Result<_> {
        let origin = web_url(source)?;
        let mut agent = PWSTR::null();
        context
            .settings
            .UserAgent(&mut agent)
            .map_err(io::Error::other)?;
        let request = Request::new(message, CoTaskMemPWSTR::from(agent).to_string())?;
        if !connect_allowed(&script.connects, &request.url, &origin) {
            return Err(invalid("请求目标未在脚本的 @connect 中声明"));
        }
        Ok((origin, request, Permit::acquire()?))
    })();
    let (origin, request, permit) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return reply(&document, receiver, id, Err(error)),
    };
    abort(&context, &script.id, id);
    let job = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    JOBS.with(|jobs| {
        jobs.borrow_mut().insert(
            job,
            Job {
                generation: context.generation.get(),
                context,
                document,
                origin,
                script_id: script.id,
                request_id: id.into(),
                receiver: receiver.into(),
                connects: script.connects,
                cancel: Arc::new(AtomicBool::new(false)),
                permit,
                request,
                hops: 0,
            },
        );
    });
    start_hop(job);
}

pub(super) fn abort(context: &Context, script: &str, id: &str) {
    JOBS.with(|jobs| {
        jobs.borrow_mut().retain(|_, job| {
            !std::ptr::eq(&*job.context, context) || job.script_id != script || job.request_id != id
        });
    });
}

unsafe fn finish(job: usize, result: io::Result<Response>) {
    let Some(job) = JOBS.with(|jobs| jobs.borrow_mut().remove(&job)) else {
        return;
    };
    if job.context.generation.get() == job.generation {
        reply(
            &job.document,
            &job.receiver,
            &job.request_id,
            result.map(|response| (response, job.request.url.clone())),
        );
    }
}

unsafe fn cookie_header(cookies: Option<ICoreWebView2CookieList>, tls: bool) -> Result<String> {
    let Some(cookies) = cookies else {
        return Ok(String::new());
    };
    let mut count = 0;
    cookies.Count(&mut count)?;
    let mut header = Vec::new();
    for index in 0..count {
        let cookie = cookies.GetValueAtIndex(index)?;
        let mut secure = windows::core::BOOL::default();
        cookie.IsSecure(&mut secure)?;
        if secure.as_bool() && !tls {
            continue;
        }
        let (mut name, mut value) = (PWSTR::null(), PWSTR::null());
        cookie.Name(&mut name)?;
        let name = CoTaskMemPWSTR::from(name).to_string();
        cookie.Value(&mut value)?;
        let value = CoTaskMemPWSTR::from(value).to_string();
        if header_token(&name) && header_value(&value) && !value.contains(';') {
            header.push(format!("{name}={value}"));
        }
    }
    Ok(header.join("; "))
}

unsafe fn start_hop(id: usize) {
    let Some((cookies, url, cookie)) = JOBS.with(|jobs| {
        let jobs = jobs.borrow();
        let job = jobs.get(&id)?;
        let cookie = !job.request.anonymous
            && !job.request.suppress_credentials
            && !job.request.headers.iter().any(|(name, _)| name == "cookie");
        Some((job.context.cookies.clone(), job.request.url.clone(), cookie))
    }) else {
        return;
    };
    if !cookie {
        return run_hop(id, String::new());
    }
    let tls = url.scheme() == "https";
    let callback = GetCookiesCompletedHandler::create(Box::new(move |result, cookies| {
        match result.and_then(|_| cookie_header(cookies, tls)) {
            Ok(cookies) => run_hop(id, cookies),
            Err(error) => finish(id, Err(io::Error::other(error))),
        }
        Ok(())
    }));
    if let Err(error) = cookies.GetCookies(&HSTRING::from(url.as_str()), &callback) {
        finish(id, Err(io::Error::other(error)));
    }
}

unsafe fn run_hop(id: usize, cookie: String) {
    let Some((hwnd, mut request, cancel, permit)) = JOBS.with(|jobs| {
        let jobs = jobs.borrow();
        let job = jobs.get(&id)?;
        Some((
            job.context.hwnd.0 as usize,
            job.request.clone(),
            job.cancel.clone(),
            job.permit.clone(),
        ))
    }) else {
        return;
    };
    if !cookie.is_empty() {
        request.headers.push(("cookie".into(), cookie));
    }
    if let Err(error) = thread::Builder::new()
        .name("traychrome-script-http".into())
        .spawn(move || {
            let result = transport(&request, &cancel);
            drop(permit);
            if !cancel.load(Ordering::Relaxed) {
                let mut completed = COMPLETED.lock().unwrap_or_else(|lock| lock.into_inner());
                completed.push((hwnd, id, result));
                if unsafe {
                    PostMessageW(Some(HWND(hwnd as *mut _)), XHR_STEP, WPARAM(0), LPARAM(0))
                }
                .is_err()
                {
                    completed.retain(|(_, item, _)| *item != id);
                }
            }
        })
    {
        finish(id, Err(error));
    }
}

pub(crate) unsafe fn dispatch_http(hwnd: HWND) {
    let mut steps = Vec::new();
    {
        let mut completed = COMPLETED.lock().unwrap_or_else(|lock| lock.into_inner());
        let queue = std::mem::take(&mut *completed);
        for (target, id, result) in queue {
            if target == hwnd.0 as usize {
                steps.push((id, result));
            } else {
                completed.push((target, id, result));
            }
        }
    }
    for (id, result) in steps {
        let Ok(response) = result else {
            finish(id, result);
            continue;
        };
        let Some(location) = response
            .location
            .as_ref()
            .filter(|_| matches!(response.status, 301 | 302 | 303 | 307 | 308))
        else {
            finish(id, Ok(response));
            continue;
        };
        let redirect = JOBS.with(|jobs| -> io::Result<()> {
            let mut jobs = jobs.borrow_mut();
            let job = jobs.get_mut(&id).ok_or_else(|| invalid("请求已取消"))?;
            if job.hops >= MAX_HOPS {
                return Err(invalid("HTTP 重定向次数过多"));
            }
            let url = job.request.url.join(location).map_err(io::Error::other)?;
            let url = web_url(url.as_str())?;
            if !connect_allowed(&job.connects, &url, &job.origin) {
                return Err(invalid("重定向目标未在脚本的 @connect 中声明"));
            }
            job.hops += 1;
            job.request.redirect(url, response.status);
            Ok(())
        });
        match redirect {
            Ok(()) => start_hop(id),
            Err(error) => finish(id, Err(error)),
        }
    }
}

fn curl_option(config: &mut String, name: &str, value: &str) {
    config.push_str(name);
    config.push_str(" = \"");
    for ch in value.chars() {
        match ch {
            '\\' => config.push_str("\\\\"),
            '"' => config.push_str("\\\""),
            '\n' => config.push_str("\\n"),
            '\r' => config.push_str("\\r"),
            '\t' => config.push_str("\\t"),
            '\u{b}' => config.push_str("\\v"),
            _ => config.push(ch),
        }
    }
    config.push_str("\"\n");
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "请求超时")
}

fn transport(request: &Request, cancel: &AtomicBool) -> io::Result<Response> {
    let timeout = request
        .deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(timed_out)?;
    let mut config = String::new();
    for (name, value) in &request.headers {
        let header = if value.is_empty() {
            format!("{name};")
        } else {
            format!("{name}: {value}")
        };
        curl_option(&mut config, "header", &header);
    }
    if let Some(body) = &request.body {
        curl_option(&mut config, "data-raw", body);
    }
    // Pass header and body data through stdin to keep credentials out of process arguments.
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut command = Command::new(Path::new(&system_root).join(r"System32\curl.exe"));
    command.creation_flags(CREATE_NO_WINDOW).args([
        "--disable",
        "--config",
        "-",
        "--silent",
        "--include",
        "--suppress-connect-headers",
        "--max-filesize",
        &MAX_RESPONSE.to_string(),
        "--compressed",
        "--globoff",
        "--proto",
        "=http,https",
        "--max-time",
        &format!("{:.3}", timeout.as_secs_f64().max(0.001)),
    ]);
    if request.method == "HEAD" {
        command.arg("--head");
    } else {
        command.args(["--request", &request.method]);
    }
    let mut child = command
        .args(["--", request.url.as_str()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let writer = match thread::Builder::new().spawn(move || stdin.write_all(config.as_bytes())) {
        Ok(writer) => writer,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let reader_limit = MAX_RESPONSE + MAX_HEADERS + 1;
    let reader = thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(reader_limit).read_to_end(&mut bytes)?;
        Ok::<_, io::Error>(bytes)
    });
    let Ok(reader) = reader else {
        let _ = child.kill();
        let _ = child.wait();
        let _ = writer.join();
        return Err(io::Error::other("无法读取 HTTP 响应"));
    };
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err(io::Error::new(io::ErrorKind::Interrupted, "请求已取消"));
        }
        if request.deadline <= Instant::now() {
            break Err(timed_out());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(error) => break Err(error),
        }
    };
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let bytes = reader
        .join()
        .map_err(|_| io::Error::other("HTTP 响应读取失败"))??;
    let wrote = writer
        .join()
        .map_err(|_| io::Error::other("HTTP 请求写入失败"))?;
    let status = status?;
    if bytes.len() as u64 >= reader_limit || status.code() == Some(63) {
        return Err(invalid("HTTP 响应超过 50 MiB"));
    }
    if status.code() == Some(28) {
        return Err(timed_out());
    }
    if !status.success() {
        return Err(io::Error::other("HTTP 请求失败"));
    }
    wrote?;
    parse_response(bytes)
}

fn parse_response(bytes: Vec<u8>) -> io::Result<Response> {
    let mut start = 0;
    loop {
        let data = &bytes[start..];
        let end = data[..data.len().min(MAX_HEADERS as usize)]
            .windows(4)
            .position(|ending| ending == b"\r\n\r\n")
            .ok_or_else(|| invalid("HTTP 响应头无效或过大"))?;
        let decoded = String::from_utf8_lossy(&data[..end]);
        let (status, headers) = decoded.split_once("\r\n").unwrap_or((&decoded, ""));
        let mut parts = status.trim_end().splitn(3, ' ');
        if !parts.next().is_some_and(|line| line.starts_with("HTTP/")) {
            return Err(invalid("无效的 HTTP 响应状态"));
        }
        let status: u16 = parts
            .next()
            .and_then(|part| part.parse().ok())
            .ok_or_else(|| invalid("无效的 HTTP 响应状态"))?;
        let body_start = start + end + 4;
        if (100..200).contains(&status) && status != 101 {
            start = body_start;
            continue;
        }
        if (bytes.len() - body_start) as u64 > MAX_RESPONSE {
            return Err(invalid("HTTP 响应超过 50 MiB"));
        }
        let mut content_type = String::new();
        let mut location = None;
        for (name, value) in headers
            .split("\r\n")
            .filter_map(|line| line.split_once(':'))
        {
            if name.eq_ignore_ascii_case("content-type") {
                content_type = value.trim().into();
            } else if name.eq_ignore_ascii_case("location") {
                location = Some(value.trim().into());
            }
        }
        return Ok(Response {
            status,
            reason: parts.next().unwrap_or_default().into(),
            headers: headers.into(),
            content_type,
            location,
            body: bytes[body_start..].to_vec(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_connect_hosts_and_omits_credentials_on_cross_origin_redirect() {
        let source = web_url("http://localhost/start").unwrap();
        assert!(connect_allowed(
            &["self".into()],
            &web_url("http://localhost:3000/").unwrap(),
            &source
        ));
        assert!(connect_allowed(
            &["example.test".into()],
            &web_url("https://sub.example.test/").unwrap(),
            &source
        ));
        assert!(!connect_allowed(
            &["example.test".into()],
            &web_url("https://badexample.test/").unwrap(),
            &source
        ));
        assert!(web_url("http://login@example.test/").is_err());
        let mut request = Request::new(&json!({
            "url": source.as_str(), "method": "POST", "headers": {"Cookie":"demo", "Authorization":"Bearer synthetic"},
            "data": "test",
        }), "test".into()).unwrap();
        request.redirect(web_url("https://example.test/").unwrap(), 302);
        assert_eq!(request.method, "GET");
        assert!(request.suppress_credentials && request.body.is_none());
        assert_eq!(request.headers, [("user-agent".into(), "test".into())]);
        assert!(Request::new(
            &json!({"url":source.as_str(),"headers":{"Host":"other.test"}}),
            "test".into()
        )
        .is_err());
    }
}
