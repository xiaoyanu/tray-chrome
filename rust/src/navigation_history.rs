use super::*;
use serde::Deserialize;
use std::cell::Cell;
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;

pub(super) const REQUEST: u32 = WM_APP + 23;
pub(super) const READY: u32 = WM_APP + 24;
const MAX_ENTRIES: usize = 100;

thread_local! {
    static REQUEST_ID: Cell<u64> = const { Cell::new(0) };
    static MENU: RefCell<Option<HistoryMenu>> = const { RefCell::new(None) };
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NavigationHistory {
    current_index: usize,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: i32,
    url: String,
    title: String,
}

impl Entry {
    fn label(&self) -> HSTRING {
        let title = if self.title.trim().is_empty() {
            &self.url
        } else {
            &self.title
        };
        let mut chars = title.chars();
        let mut label: String = chars
            .by_ref()
            .take(72)
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        if chars.next().is_some() {
            label.push('…');
        }
        HSTRING::from(label.replace('&', "&&"))
    }
}

struct HistoryMenu {
    request_id: u64,
    tab: usize,
    anchor: HWND,
    entries: Vec<Entry>,
}

pub(super) unsafe fn request(hwnd: HWND, direction: usize) {
    let request_id = REQUEST_ID.with(|value| {
        value.set(value.get().wrapping_add(1));
        value.get()
    });
    let Some((tab, anchor, view)) = APP.with(|state| {
        let state = state.try_borrow().ok()?;
        let app = state.as_ref().filter(|app| app.visible && !app.locked)?;
        let anchor = match direction {
            BACK => app.toolbar.back,
            FORWARD => app.toolbar.forward,
            _ => return None,
        };
        IsWindowVisible(anchor).as_bool().then_some(())?;
        Some((app.active_tab_id()?, anchor, app.active_core()?))
    }) else {
        return;
    };
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
            result?;
            if REQUEST_ID.with(Cell::get) != request_id {
                return Ok(());
            }
            let Ok(NavigationHistory {
                current_index,
                mut entries,
            }) = serde_json::from_str(&json)
            else {
                return Ok(());
            };
            if current_index >= entries.len() {
                return Ok(());
            }
            if direction == BACK {
                entries.truncate(current_index);
                entries.reverse();
            } else {
                entries.drain(..=current_index);
            }
            entries.truncate(MAX_ENTRIES);
            if !entries.is_empty() {
                MENU.with(|pending| {
                    *pending.borrow_mut() = Some(HistoryMenu {
                        request_id,
                        tab,
                        anchor,
                        entries,
                    })
                });
                PostMessageW(Some(hwnd), READY, WPARAM(0), LPARAM(0))?;
            }
            Ok(())
        }));
    let _ = view.CallDevToolsProtocolMethod(w!("Page.getNavigationHistory"), w!("{}"), &handler);
}

pub(super) unsafe fn show(hwnd: HWND) {
    let Some(HistoryMenu {
        request_id,
        tab,
        anchor,
        entries,
    }) = MENU.with(|pending| pending.borrow_mut().take())
    else {
        return;
    };
    let still_active = |app: &App| {
        REQUEST_ID.with(Cell::get) == request_id
            && app.visible
            && !app.locked
            && app.active_tab_id() == Some(tab)
    };
    if !APP.with(|state| {
        state
            .try_borrow()
            .ok()
            .is_some_and(|app| app.as_ref().is_some_and(still_active))
    }) {
        return;
    }
    let mut bounds = RECT::default();
    if !IsWindowVisible(anchor).as_bool() || GetWindowRect(anchor, &mut bounds).is_err() {
        return;
    }
    let Ok(menu) = CreatePopupMenu() else { return };
    for (index, entry) in entries.iter().enumerate() {
        let _ = AppendMenuW(menu, MF_STRING, index + 1, &entry.label());
    }
    let command = library::pick(
        hwnd,
        menu,
        POINT {
            x: bounds.left,
            y: bounds.bottom,
        },
        TPM_TOPALIGN,
    );
    let Some(entry) = command.checked_sub(1).and_then(|index| entries.get(index)) else {
        return;
    };
    mutate(|app| {
        let Some(tab) = app.tabs.get(app.active).filter(|_| still_active(app)) else {
            return;
        };
        let args = HSTRING::from(json!({"entryId": entry.id}).to_string());
        tab.with_view(move |view| {
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ =
                view.CallDevToolsProtocolMethod(w!("Page.navigateToHistoryEntry"), &args, &done);
        });
        app.address_focus = false;
        app.restore_focus();
    });
}
