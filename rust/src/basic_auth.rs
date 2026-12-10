use crate::data;
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, CoTaskMemPWSTR,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2BasicAuthenticationRequestedEventArgs,
        ICoreWebView2BasicAuthenticationResponse, ICoreWebView2Deferral, ICoreWebView2_10,
    },
};
use windows::{
    core::{w, Error, Interface, Result, HSTRING, PWSTR},
    Win32::{
        Foundation::{LocalFree, E_FAIL, HLOCAL, HWND, LPARAM, RECT, WPARAM},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        },
        Security::Cryptography::{
            CryptBinaryToStringW, CryptProtectData, CryptStringToBinaryW, CryptUnprotectData,
            CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB, CRYPT_STRING, CRYPT_STRING_BASE64,
            CRYPT_STRING_NOCRLF,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{CheckDlgButton, IsDlgButtonChecked, BST_CHECKED, EM_SETLIMITTEXT},
            Input::KeyboardAndMouse::SetFocus,
            WindowsAndMessaging::*,
        },
    },
};

pub(super) const PROMPT: u32 = WM_APP + 45;
const ENTROPY: &[u8] = b"TrayChrome.BasicAuth";
const RETRY_WINDOW: Duration = Duration::from_secs(10);
const DESCRIPTION: i32 = 100;
const USER_NAME: i32 = 101;
const PASSWORD: i32 = 102;
const REMEMBER: i32 = 103;
const MAX_INPUT: usize = 4096;

thread_local! {
    static PENDING: RefCell<VecDeque<Pending>> = const { RefCell::new(VecDeque::new()) };
    static DIALOG: Cell<Option<(HWND, HWND)>> = const { Cell::new(None) };
    static ATTEMPTS: RefCell<HashMap<(PathBuf, String), Instant>> = RefCell::new(HashMap::new());
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
    origin: String,
    user_name: String,
    password: String,
}

fn origin(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

fn find(root: &Path, origin: &str) -> io::Result<Option<Entry>> {
    Ok(
        data::read_json::<Vec<Entry>>(&root.join("basic-auth.json"))?
            .into_iter()
            .find(|entry| entry.origin == origin),
    )
}

pub(super) fn has_saved(root: &Path, url: &str) -> bool {
    origin(url).is_some_and(|origin| find(root, &origin).is_ok_and(|entry| entry.is_some()))
}

pub(super) fn forget(root: &Path, url: &str) -> io::Result<()> {
    let Some(origin) = origin(url) else {
        return Ok(());
    };
    data::update_json::<Vec<Entry>, _>(&root.join("basic-auth.json"), |entries| {
        entries.retain(|entry| entry.origin != origin);
        Ok(())
    })?;
    ATTEMPTS.with(|attempts| attempts.borrow_mut().remove(&(root.to_owned(), origin)));
    Ok(())
}

fn save(root: &Path, origin: &str, auth: &Login) -> io::Result<()> {
    let password = encrypt(&auth.password).map_err(io::Error::other)?;
    data::update_json::<Vec<Entry>, _>(&root.join("basic-auth.json"), |entries| {
        entries.retain(|entry| entry.origin != origin);
        entries.push(Entry {
            origin: origin.into(),
            user_name: auth.user_name.clone(),
            password,
        });
        Ok(())
    })
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

#[derive(Default)]
struct DpapiOutput(CRYPT_INTEGER_BLOB);

impl DpapiOutput {
    fn bytes(&self) -> &[u8] {
        if self.0.cbData == 0 {
            return &[];
        }
        // A successful DPAPI call owns this allocation until LocalFree.
        unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for DpapiOutput {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            unsafe {
                for index in 0..self.0.cbData as usize {
                    self.0.pbData.add(index).write_volatile(0);
                }
                LocalFree(Some(HLOCAL(self.0.pbData.cast())));
            }
        }
    }
}

fn encrypt(password: &str) -> Result<String> {
    let mut output = DpapiOutput::default();
    let mut length = 0;
    let flags = CRYPT_STRING(CRYPT_STRING_BASE64.0 | CRYPT_STRING_NOCRLF);
    unsafe {
        CryptProtectData(
            &blob(password.as_bytes()),
            w!(""),
            Some(&blob(ENTROPY)),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )?;
        CryptBinaryToStringW(output.bytes(), flags, None, &mut length).ok()?;
        let mut encoded = vec![0; length as usize];
        CryptBinaryToStringW(
            output.bytes(),
            flags,
            Some(PWSTR(encoded.as_mut_ptr())),
            &mut length,
        )
        .ok()?;
        Ok(String::from_utf16_lossy(&encoded[..length as usize]))
    }
}

fn decrypt(value: &str) -> Result<String> {
    let encoded: Vec<u16> = value.encode_utf16().collect();
    let mut length = 0;
    let mut output = DpapiOutput::default();
    unsafe {
        CryptStringToBinaryW(&encoded, CRYPT_STRING_BASE64, None, &mut length, None, None)?;
        let mut encrypted = vec![0; length as usize];
        CryptStringToBinaryW(
            &encoded,
            CRYPT_STRING_BASE64,
            Some(encrypted.as_mut_ptr()),
            &mut length,
            None,
            None,
        )?;
        CryptUnprotectData(
            &blob(&encrypted[..length as usize]),
            None,
            Some(&blob(ENTROPY)),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )?;
    }
    String::from_utf8(output.bytes().to_vec())
        .map_err(|_| Error::new(E_FAIL, "无法读取已保存的登录信息"))
}

struct Pending {
    hwnd: HWND,
    root: PathBuf,
    origin: String,
    challenge: String,
    args: ICoreWebView2BasicAuthenticationRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl Drop for Pending {
    fn drop(&mut self) {
        unsafe {
            let _ = self.deferral.Complete();
        }
    }
}

pub(super) unsafe fn attach(view: &ICoreWebView2, root: PathBuf, hwnd: HWND) -> Result<()> {
    let Ok(view) = view.cast::<ICoreWebView2_10>() else {
        return Ok(());
    };
    let handler = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        if crate::privacy::locked() {
            return args.SetCancel(true);
        }
        let mut challenge = PWSTR::null();
        args.Challenge(&mut challenge)?;
        let challenge = CoTaskMemPWSTR::from(challenge).to_string();
        // Other HTTP authentication schemes retain WebView2's own prompt.
        if !challenge
            .split_ascii_whitespace()
            .next()
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("basic"))
        {
            return Ok(());
        }
        let mut uri = PWSTR::null();
        args.Uri(&mut uri)?;
        let Some(origin) = origin(&CoTaskMemPWSTR::from(uri).to_string()) else {
            return Ok(());
        };
        let pending = Pending {
            deferral: args.GetDeferral()?,
            args,
            hwnd,
            root: root.clone(),
            origin,
            challenge,
        };
        if let Err(error) = PostMessageW(Some(hwnd), PROMPT, WPARAM(0), LPARAM(0)) {
            let _ = pending.args.SetCancel(true);
            return Err(error);
        }
        PENDING.with(|queue| queue.borrow_mut().push_back(pending));
        Ok(())
    }));
    view.add_BasicAuthenticationRequested(&handler, &mut 0)?;
    Ok(())
}

pub(super) unsafe fn dispatch(hwnd: HWND) {
    if DIALOG.with(|dialog| dialog.get().is_some()) {
        return;
    }
    while let Some(pending) = pop_for(hwnd) {
        handle(pending);
    }
}

fn pop_for(hwnd: HWND) -> Option<Pending> {
    PENDING.with(|queue| {
        let mut queue = queue.borrow_mut();
        let index = queue.iter().position(|pending| pending.hwnd == hwnd)?;
        queue.remove(index)
    })
}

pub(super) unsafe fn cancel(hwnd: HWND) {
    if let Some((owner, dialog)) = DIALOG.with(Cell::get) {
        if owner == hwnd {
            let _ = EndDialog(dialog, IDCANCEL.0 as isize);
        }
    }
    while let Some(pending) = pop_for(hwnd) {
        let _ = pending.args.SetCancel(true);
    }
}

unsafe fn handle(pending: Pending) {
    let Ok(response) = pending.args.Response() else {
        return;
    };
    let key = (pending.root.clone(), pending.origin.clone());
    let retry = ATTEMPTS.with(|attempts| {
        let mut attempts = attempts.borrow_mut();
        attempts.retain(|_, time| time.elapsed() < RETRY_WINDOW);
        attempts.remove(&key).is_some()
    });
    let saved = find(&pending.root, &pending.origin).ok().flatten();
    if !retry {
        if let Some(entry) = &saved {
            if let Ok(password) = decrypt(&entry.password) {
                if fill(&response, &entry.user_name, &password).is_ok() {
                    ATTEMPTS.with(|attempts| attempts.borrow_mut().insert(key, Instant::now()));
                    return;
                }
            }
        }
    }

    let warning = if retry && saved.is_some() {
        "\r\n已保存的账号登录失败，请重新输入。"
    } else {
        ""
    };
    let description = format!("{}\r\n{}{}", pending.origin, pending.challenge, warning);
    let user_name = saved.as_ref().map_or("", |entry| entry.user_name.as_str());
    let login = match prompt(pending.hwnd, &description, user_name) {
        Ok(Some(login)) => login,
        Ok(None) => {
            let _ = pending.args.SetCancel(true);
            return;
        }
        Err(error) => {
            let _ = pending.args.SetCancel(true);
            let hwnd = pending.hwnd;
            drop(pending);
            super::show_error(hwnd, &error);
            return;
        }
    };
    if fill(&response, &login.user_name, &login.password).is_err() {
        let _ = pending.args.SetCancel(true);
        return;
    }
    let saved = if login.remember {
        save(&pending.root, &pending.origin, &login)
    } else if saved.is_some() {
        forget(&pending.root, &pending.origin)
    } else {
        Ok(())
    };
    ATTEMPTS.with(|attempts| attempts.borrow_mut().insert(key, Instant::now()));
    let hwnd = pending.hwnd;
    drop(pending);
    if let Err(error) = saved {
        super::show_error(
            hwnd,
            &Error::new(E_FAIL, format!("保存登录信息失败：{error}")),
        );
    }
}

unsafe fn fill(
    response: &ICoreWebView2BasicAuthenticationResponse,
    user: &str,
    password: &str,
) -> Result<()> {
    response.SetUserName(&HSTRING::from(user))?;
    response.SetPassword(&HSTRING::from(password))
}

struct Login {
    user_name: String,
    password: String,
    remember: bool,
}

struct Dialog<'a> {
    owner: HWND,
    description: &'a str,
    user_name: &'a str,
    login: Option<Login>,
}

unsafe fn prompt(owner: HWND, description: &str, user_name: &str) -> Result<Option<Login>> {
    let instance = GetModuleHandleW(None)?;
    let mut dialog = Dialog {
        owner,
        description,
        user_name,
        login: None,
    };
    let template = dialog_template();
    let result = DialogBoxIndirectParamW(
        Some(instance.into()),
        template.as_ptr().cast(),
        IsWindowVisible(owner).as_bool().then_some(owner),
        Some(dialog_proc),
        LPARAM((&mut dialog as *mut Dialog<'_>) as isize),
    );
    DIALOG.with(|active| active.set(None));
    if result == -1 {
        Err(Error::from_thread())
    } else {
        Ok(dialog.login)
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0);
            let dialog = &*(l.0 as *const Dialog<'_>);
            DIALOG.with(|active| active.set(Some((dialog.owner, hwnd))));
            let _ = SetDlgItemTextW(hwnd, DESCRIPTION, &HSTRING::from(dialog.description));
            let _ = SetDlgItemTextW(hwnd, USER_NAME, &HSTRING::from(dialog.user_name));
            let _ = CheckDlgButton(hwnd, REMEMBER, BST_CHECKED);
            for id in [USER_NAME, PASSWORD] {
                let _ =
                    SendDlgItemMessageW(hwnd, id, EM_SETLIMITTEXT, WPARAM(MAX_INPUT), LPARAM(0));
            }
            center_if_owned(hwnd, dialog.owner);
            crate::corners::apply_popup(hwnd);
            let control = if dialog.user_name.is_empty() {
                USER_NAME
            } else {
                PASSWORD
            };
            if let Ok(control) = GetDlgItem(Some(hwnd), control) {
                let _ = SetFocus(Some(control));
                return 0;
            }
            1
        }
        WM_COMMAND if w.0 as u16 == IDOK.0 as u16 => {
            let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Dialog<'_>;
            if let Some(dialog) = data.as_mut() {
                dialog.login = Some(Login {
                    user_name: input(hwnd, USER_NAME),
                    password: input(hwnd, PASSWORD),
                    remember: IsDlgButtonChecked(hwnd, REMEMBER) == BST_CHECKED.0,
                });
            }
            let _ = EndDialog(hwnd, IDOK.0 as isize);
            1
        }
        WM_CLOSE => {
            let _ = EndDialog(hwnd, IDCANCEL.0 as isize);
            1
        }
        WM_COMMAND if w.0 as u16 == IDCANCEL.0 as u16 => {
            let _ = EndDialog(hwnd, IDCANCEL.0 as isize);
            1
        }
        _ => 0,
    }
}

unsafe fn input(hwnd: HWND, id: i32) -> String {
    let mut buffer = vec![0; MAX_INPUT + 1];
    let length = GetDlgItemTextW(hwnd, id, &mut buffer) as usize;
    String::from_utf16_lossy(&buffer[..length])
}

unsafe fn center_if_owned(hwnd: HWND, owner: HWND) {
    let mut parent = RECT::default();
    let mut window = RECT::default();
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !IsWindowVisible(owner).as_bool()
        || GetWindowRect(owner, &mut parent).is_err()
        || GetWindowRect(hwnd, &mut window).is_err()
        || !GetMonitorInfoW(
            MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        )
        .as_bool()
    {
        return;
    }
    let width = window.right - window.left;
    let height = window.bottom - window.top;
    let work = monitor.rcWork;
    let x = ((parent.left + parent.right - width) / 2)
        .clamp(work.left, (work.right - width).max(work.left));
    let y = ((parent.top + parent.bottom - height) / 2)
        .clamp(work.top, (work.bottom - height).max(work.top));
    let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
}

fn word_string(words: &mut Vec<u16>, value: &str) {
    words.extend(value.encode_utf16().chain([0]));
}

fn dword(words: &mut Vec<u16>, value: u32) {
    words.extend([value as u16, (value >> 16) as u16]);
}

fn dialog_template() -> Vec<u32> {
    const STATIC: u16 = 0x82;
    const EDIT: u16 = 0x81;
    const BUTTON: u16 = 0x80;
    let edit = WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32;
    let button = WS_TABSTOP.0;
    let controls = [
        (STATIC, DESCRIPTION as u16, 0x80, [12, 10, 226, 37], ""),
        (STATIC, 0xffff, 0, [12, 51, 226, 10], "用户名"),
        (EDIT, USER_NAME as u16, edit, [12, 63, 226, 14], ""),
        (STATIC, 0xffff, 0, [12, 81, 226, 10], "密码"),
        (
            EDIT,
            PASSWORD as u16,
            edit | ES_PASSWORD as u32,
            [12, 93, 226, 14],
            "",
        ),
        (
            BUTTON,
            REMEMBER as u16,
            button | BS_AUTOCHECKBOX as u32,
            [12, 114, 226, 12],
            "记住此站点的账号（加密保存，下次自动登录）",
        ),
        (
            BUTTON,
            IDOK.0 as u16,
            button | BS_DEFPUSHBUTTON as u32,
            [130, 137, 50, 15],
            "登录",
        ),
        (
            BUTTON,
            IDCANCEL.0 as u16,
            button,
            [188, 137, 50, 15],
            "取消",
        ),
    ];
    let mut words = Vec::new();
    dword(
        &mut words,
        (WS_POPUP | WS_CAPTION | WS_SYSMENU).0 | (DS_CENTER | DS_MODALFRAME | DS_SETFONT) as u32,
    );
    dword(&mut words, WS_EX_TOPMOST.0);
    words.extend([controls.len() as u16, 0, 0, 250, 163, 0, 0]);
    word_string(&mut words, "登录");
    words.push(9);
    word_string(&mut words, "Microsoft YaHei UI");
    for (class, id, style, rect, title) in controls {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        dword(&mut words, (WS_CHILD | WS_VISIBLE).0 | style);
        dword(&mut words, 0);
        words.extend(rect);
        words.extend([id, 0xffff, class]);
        word_string(&mut words, title);
        words.push(0);
    }
    // Each DLGTEMPLATE and DLGITEMTEMPLATE must be DWORD-aligned.
    words
        .chunks(2)
        .map(|pair| {
            u32::from(pair[0]) | (u32::from(pair.get(1).copied().unwrap_or_default()) << 16)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_scope_includes_scheme_host_and_port() {
        assert_eq!(
            origin("https://ExAmPlE.test:443/a"),
            "https://example.test".to_owned().into()
        );
        assert_ne!(
            origin("https://example.test"),
            origin("http://example.test")
        );
        assert_ne!(
            origin("https://example.test"),
            origin("https://example.test:8443")
        );
        assert_eq!(
            origin("https://secret@example.test/a"),
            origin("https://example.test")
        );
        assert_eq!(origin("file:///C:/foo"), None);
    }

    #[test]
    fn dpapi_persistence_and_forget_keep_sites_separate() {
        let root = std::env::temp_dir().join(format!("traychrome-auth-{}", std::process::id()));
        let _ = std::fs::create_dir(&root);
        let auth = Login {
            user_name: "fixture".into(),
            password: "测试 password".into(),
            remember: true,
        };
        let a = "http://127.0.0.1:8000";
        let b = "http://127.0.0.1:9000";
        save(&root, a, &auth).unwrap();
        save(&root, b, &auth).unwrap();
        let entry = find(&root, a).unwrap().unwrap();
        assert_eq!(decrypt(&entry.password).unwrap(), auth.password);
        let json = std::fs::read_to_string(root.join("basic-auth.json")).unwrap();
        assert!(json.contains("\"UserName\": \"fixture\""));
        assert!(!json.contains(&auth.password));
        assert!(decrypt("invalid").is_err());
        forget(&root, &format!("{a}/some/path")).unwrap();
        assert!(!has_saved(&root, a));
        assert!(has_saved(&root, b));
        std::fs::remove_file(root.join("basic-auth.json")).unwrap();
        std::fs::remove_file(root.join("basic-auth.json.lock")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
