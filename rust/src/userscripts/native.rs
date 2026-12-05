use super::*;
use crate::{mutate, show_error};
use windows::core::Error;
use windows::Win32::{
    Foundation::{GlobalFree, E_FAIL, HANDLE},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        Ole::CF_UNICODETEXT,
    },
    UI::{
        Shell::{Shell_NotifyIconW, NIF_INFO, NIIF_INFO, NIM_MODIFY},
        WindowsAndMessaging::WM_APP,
    },
};

pub(crate) const MESSAGE: u32 = WM_APP + 47;

thread_local! {
    static PENDING: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

pub(super) enum Action {
    OpenTab { url: String, active: bool },
    Clipboard(String),
    Notify { title: String, text: String },
}

impl Action {
    pub(super) fn parse(kind: &str, message: &Value) -> Option<Self> {
        match kind {
            "openTab" => Some(Self::OpenTab {
                url: message["url"]
                    .as_str()
                    .filter(|url| is_http_url(url))?
                    .into(),
                active: message["active"].as_bool().unwrap_or(false),
            }),
            "clipboard" => Some(Self::Clipboard(message["text"].as_str()?.into())),
            "notify" => Some(Self::Notify {
                title: message["title"].as_str()?.into(),
                text: message["text"].as_str()?.into(),
            }),
            _ => None,
        }
    }
}

pub(super) fn queue(hwnd: HWND, action: Action) -> Result<()> {
    unsafe { PostMessageW(Some(hwnd), MESSAGE, WPARAM(0), LPARAM(0))? };
    PENDING.with(|pending| pending.borrow_mut().push(action));
    Ok(())
}

pub(crate) unsafe fn dispatch(hwnd: HWND) {
    let actions = PENDING.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
    for action in actions {
        match action {
            Action::OpenTab { url, active } => mutate(|app| app.open_script_tab(url, active)),
            Action::Clipboard(text) => {
                if let Err(error) = write_clipboard(hwnd, &text) {
                    show_error(
                        hwnd,
                        &Error::new(E_FAIL, format!("写入剪贴板失败：{error}")),
                    );
                }
            }
            Action::Notify { title, text } => mutate(|app| {
                let mut icon = app.tray;
                icon.uFlags = NIF_INFO;
                icon.dwInfoFlags = NIIF_INFO;
                copy_notification_text(&mut icon.szInfoTitle, &title);
                copy_notification_text(&mut icon.szInfo, &text);
                let _ = Shell_NotifyIconW(NIM_MODIFY, &icon);
            }),
        }
    }
}

fn copy_notification_text(buffer: &mut [u16], text: &str) {
    let limit = buffer.len() - 1;
    for (index, ch) in text.encode_utf16().take(limit).enumerate() {
        if ch == 0 || (index + 1 == limit && (0xd800..=0xdbff).contains(&ch)) {
            buffer[index] = 0;
            return;
        }
        buffer[index] = ch;
    }
}

unsafe fn write_clipboard(hwnd: HWND, text: &str) -> Result<()> {
    let wide: Vec<_> = text
        .split('\0')
        .next()
        .unwrap_or_default()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * std::mem::size_of::<u16>())?;
    let result = (|| {
        let buffer = GlobalLock(memory).cast::<u16>();
        if buffer.is_null() {
            return Err(Error::from_thread());
        }
        buffer.copy_from_nonoverlapping(wide.as_ptr(), wide.len());
        let _ = GlobalUnlock(memory);
        OpenClipboard(Some(hwnd))?;
        let result = EmptyClipboard()
            .and_then(|()| SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0))));
        let _ = CloseClipboard();
        result
    })();
    if result.is_err() {
        let _ = GlobalFree(Some(memory));
    }
    result.map(|_| ())
}
