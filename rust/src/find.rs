use super::*;
use webview2_com::{
    ExecuteScriptCompletedHandler, FindActiveMatchIndexChangedEventHandler,
    FindMatchCountChangedEventHandler, FindStartCompletedHandler,
    Microsoft::Web::WebView2::Win32::*,
};
use windows::core::Interface;

pub(super) const TIMER: usize = 92;
pub(super) const CHANGED: u32 = WM_APP + 21;

#[derive(Default)]
pub(super) struct Find {
    pub(super) open: bool,
    pub(super) term: String,
    pub(super) count: String,
    session: Option<Session>,
}

struct Session {
    api: ICoreWebView2Find,
    term: String,
    index_token: i64,
    count_token: i64,
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = self.api.remove_ActiveMatchIndexChanged(self.index_token);
            let _ = self.api.remove_MatchCountChanged(self.count_token);
            let _ = self.api.Stop();
        }
    }
}

impl App {
    pub(super) unsafe fn find_action(&mut self, action: usize) {
        match action {
            FIND => {
                if self.active_core().is_none() {
                    return;
                }
                let already_open = self.find.open;
                self.find.open = true;
                self.layout();
                self.chrome.focus("find");
                if !already_open && self.find.term.is_empty() {
                    self.fill_find_selection();
                } else if !already_open {
                    self.start_find();
                }
            }
            FIND_CLOSE => self.close_find(),
            FIND_NEXT | FIND_PREVIOUS => {
                if !self.find.open {
                    self.find_action(FIND);
                    return;
                }
                if self
                    .find
                    .session
                    .as_ref()
                    .is_none_or(|session| session.term != self.find.term)
                {
                    self.start_find();
                    if action == FIND_NEXT {
                        return;
                    }
                }
                if let Some(session) = &self.find.session {
                    let result = if action == FIND_NEXT {
                        session.api.FindNext()
                    } else {
                        session.api.FindPrevious()
                    };
                    if result.is_err() {
                        self.find.count = "查找失败".into();
                        self.layout();
                    }
                }
            }
            _ => {}
        }
    }

    unsafe fn fill_find_selection(&self) {
        let Some(view) = self.active_core() else {
            return;
        };
        let active = self.active_tab_id();
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
            if result.is_ok() {
                if let Ok(selection) = serde_json::from_str::<String>(&json) {
                    let selection = selection.trim();
                    if !selection.is_empty()
                        && selection.chars().count() <= 200
                        && !selection.contains(['\n', '\r'])
                    {
                        mutate(|app| {
                            if app.find.open
                                && app.active_tab_id() == active
                                && app.find.term.is_empty()
                            {
                                app.set_find_term(selection.to_owned());
                                app.chrome.focus("find");
                            }
                        });
                    }
                }
            }
            Ok(())
        }));
        let _ = view.ExecuteScript(w!("String(window.getSelection?.() ?? '')"), &done);
    }

    pub(super) unsafe fn close_find(&mut self) {
        self.reset_find();
        self.find.open = false;
        self.layout();
        self.address_focus = false;
        self.restore_focus();
    }

    pub(super) unsafe fn reset_find(&mut self) {
        let _ = KillTimer(Some(self.hwnd), TIMER);
        self.find.session = None;
        self.find.count.clear();
    }

    pub(super) unsafe fn set_find_term(&mut self, value: String) {
        self.find.term = value.chars().take(512).collect();
        if self.find.open {
            SetTimer(Some(self.hwnd), TIMER, 200, None);
            self.layout();
        }
    }

    pub(super) unsafe fn start_find(&mut self) {
        self.reset_find();
        if !self.find.open {
            return;
        }
        let term = self.find.term.clone();
        if term.is_empty() {
            self.layout();
            return;
        }
        let Some((view, environment)) = self.active_core().zip(self.environment.as_ref()) else {
            return;
        };
        let hwnd = self.hwnd;
        let result = (|| {
            let api = view.cast::<ICoreWebView2_28>()?.Find()?;
            let options = environment
                .cast::<ICoreWebView2Environment15>()?
                .CreateFindOptions()?;
            options.SetFindTerm(&HSTRING::from(&term))?;
            options.SetSuppressDefaultFindDialog(true)?;
            options.SetShouldHighlightAllMatches(true)?;
            let mut session = Session {
                api,
                term,
                index_token: 0,
                count_token: 0,
            };
            session.api.add_ActiveMatchIndexChanged(
                &FindActiveMatchIndexChangedEventHandler::create(Box::new(move |_, _| {
                    notify(hwnd)
                })),
                &mut session.index_token,
            )?;
            session.api.add_MatchCountChanged(
                &FindMatchCountChangedEventHandler::create(Box::new(move |_, _| notify(hwnd))),
                &mut session.count_token,
            )?;
            session.api.Start(
                &options,
                &FindStartCompletedHandler::create(Box::new(move |_| notify(hwnd))),
            )?;
            Ok::<_, Error>(session)
        })();
        match result {
            Ok(session) => self.find.session = Some(session),
            Err(_) => {
                self.find.count = "查找失败".into();
                self.layout();
            }
        }
    }

    pub(super) unsafe fn update_find_count(&mut self) {
        let Some(session) = &self.find.session else {
            return;
        };
        let (mut index, mut count) = (0, 0);
        let _ = session.api.MatchCount(&mut count);
        let _ = session.api.ActiveMatchIndex(&mut index);
        self.find.count = if count <= 0 {
            "无结果".into()
        } else {
            format!("{}/{count}", index.max(1))
        };
        self.layout();
    }
}

fn notify(hwnd: HWND) -> Result<()> {
    unsafe { PostMessageW(Some(hwnd), CHANGED, WPARAM(0), LPARAM(0)) }
}
