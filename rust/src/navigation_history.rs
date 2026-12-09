use super::*;
use serde::Deserialize;
use std::cell::Cell;
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;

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
    fn label(&self) -> String {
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
        label
    }
}

struct HistoryMenu {
    request_id: u64,
    tab: usize,
    anchor: tray_menu::Anchor,
    forward: bool,
    entries: Vec<Entry>,
}

pub(super) fn invalidate() {
    REQUEST_ID.set(REQUEST_ID.get().wrapping_add(1));
    MENU.take();
}

pub(super) unsafe fn request(hwnd: HWND, forward: bool, anchor: tray_menu::Anchor) {
    browser::dismiss_tab_menus();
    let request_id = REQUEST_ID.get();
    let Some((tab, view)) = APP.with(|state| {
        let state = state.try_borrow().ok()?;
        let app = state.as_ref().filter(|app| app.visible && !app.locked)?;
        Some((app.active_tab_id()?, app.active_core()?))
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
            if !forward {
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
                        forward,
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
        forward,
        entries,
    }) = MENU.with(|pending| pending.borrow_mut().take())
    else {
        return;
    };
    let still_active = move |app: &App| {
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
    let items = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| tray_menu::Item::command(entry.label(), index + 1))
        .collect();
    tray_menu::open(
        hwnd,
        tray_menu::Menu::History { forward },
        Some(anchor),
        items,
        move |command, _| {
            let Some(entry) = command.checked_sub(1).and_then(|index| entries.get(index)) else {
                return;
            };
            mutate(|app| {
                let Some(tab) = app.tabs.get(app.active).filter(|_| still_active(app)) else {
                    return;
                };
                let args = HSTRING::from(json!({"entryId": entry.id}).to_string());
                tab.with_view(move |view| {
                    let done =
                        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = view.CallDevToolsProtocolMethod(
                        w!("Page.navigateToHistoryEntry"),
                        &args,
                        &done,
                    );
                });
                app.address_focus = false;
                app.restore_focus();
            });
        },
    );
}
