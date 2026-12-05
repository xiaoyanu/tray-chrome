use super::*;
use std::{rc::Weak, time::Instant};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR, ContentLoadingEventHandler,
    FrameChildFrameCreatedEventHandler, FrameCreatedEventHandler, FrameDestroyedEventHandler,
    Microsoft::Web::WebView2::Win32::*, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, StatusBarTextChangedEventHandler,
};
use windows::core::{Interface, BOOL, PWSTR};

pub(super) const SLOW_TIMER: usize = 91;

pub(super) struct Status {
    navigation: Option<u64>,
    since: Instant,
    url: String,
    network_pending: bool,
    has_content: bool,
    has_painted: bool,
    paint_requested: bool,
    link: String,
}

impl Status {
    pub(super) fn new(url: String) -> Self {
        Self {
            navigation: None,
            since: Instant::now(),
            url,
            network_pending: true,
            has_content: false,
            has_painted: false,
            paint_requested: false,
            link: String::new(),
        }
    }

    pub(super) fn link(&self) -> &str {
        &self.link
    }

    pub(super) fn clear_link(&mut self) {
        self.link.clear();
    }

    pub(super) fn loading_text(&self) -> Option<(String, Option<u32>)> {
        if !self.network_pending && self.has_painted {
            return None;
        }
        let title = if self.has_content && !self.has_painted {
            "正在显示网页…"
        } else {
            "正在加载…"
        };
        let host = preferences::site(&self.url).unwrap_or_default();
        let host = if host == "traychrome.invalid" {
            ""
        } else {
            &host
        };
        let remaining = 5000u32.saturating_sub(self.since.elapsed().as_millis().min(5000) as u32);
        let hint = if remaining != 0 {
            ""
        } else if self.network_pending {
            "  网站响应较慢，仍在等待…"
        } else {
            "  正在等待网页绘制…"
        };
        Some((
            format!("{title}  {host}{hint}"),
            (remaining != 0).then_some(remaining),
        ))
    }
}

fn notify(hwnd: HWND, id: usize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), PAGE_STATUS_CHANGED, WPARAM(id), LPARAM(0));
    }
}

pub(super) unsafe fn attach(
    view: &ICoreWebView2,
    status: &Rc<RefCell<Status>>,
    hwnd: HWND,
    id: usize,
) -> Result<()> {
    let starting = status.clone();
    view.add_NavigationStarting(
        &NavigationStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut canceled = BOOL::default();
                args.Cancel(&mut canceled)?;
                if !canceled.as_bool() {
                    let mut url = PWSTR::null();
                    let mut navigation = 0;
                    args.Uri(&mut url)?;
                    args.NavigationId(&mut navigation)?;
                    let mut status = starting.borrow_mut();
                    if status.navigation != Some(navigation) {
                        *status = Status::new(CoTaskMemPWSTR::from(url).to_string());
                        status.navigation = Some(navigation);
                    } else {
                        status.url = CoTaskMemPWSTR::from(url).to_string();
                    }
                    notify(hwnd, id);
                }
            }
            Ok(())
        })),
        &mut 0,
    )?;
    let content = status.clone();
    view.add_ContentLoading(
        &ContentLoadingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut navigation = 0;
                args.NavigationId(&mut navigation)?;
                let mut status = content.borrow_mut();
                if status.navigation == Some(navigation) {
                    status.has_content = true;
                    notify(hwnd, id);
                }
            }
            Ok(())
        })),
        &mut 0,
    )?;
    let completed = status.clone();
    view.add_NavigationCompleted(
        &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut navigation = 0;
                let mut success = BOOL::default();
                args.NavigationId(&mut navigation)?;
                args.IsSuccess(&mut success)?;
                let mut status = completed.borrow_mut();
                if status.navigation == Some(navigation) {
                    status.network_pending = false;
                    status.has_content = true;
                    status.has_painted |= !success.as_bool();
                    notify(hwnd, id);
                }
            }
            Ok(())
        })),
        &mut 0,
    )?;
    if let Ok(view12) = view.cast::<ICoreWebView2_12>() {
        view.Settings()?.SetIsStatusBarEnabled(false)?;
        let link = status.clone();
        view12.add_StatusBarTextChanged(
            &StatusBarTextChangedEventHandler::create(Box::new(move |view, _| {
                if let Some(view) = view {
                    let mut text = PWSTR::null();
                    view.cast::<ICoreWebView2_12>()?.StatusBarText(&mut text)?;
                    link.borrow_mut().link = CoTaskMemPWSTR::from(text).to_string();
                    notify(hwnd, id);
                }
                Ok(())
            })),
            &mut 0,
        )?;
    }
    Ok(())
}

pub(super) unsafe fn request_presentation(
    status: &Rc<RefCell<Status>>,
    view: &ICoreWebView2,
    hwnd: HWND,
    id: usize,
) {
    let navigation = {
        let mut status = status.borrow_mut();
        if status.paint_requested || !status.has_content || status.has_painted {
            return;
        }
        status.paint_requested = true;
        status.navigation
    };
    let painted = status.clone();
    let args = HSTRING::from(json!({
        "expression":"new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))",
        "awaitPromise":true,
        "returnByValue":true
    }).to_string());
    if view
        .CallDevToolsProtocolMethod(
            w!("Runtime.evaluate"),
            &args,
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, _| {
                let mut status = painted.borrow_mut();
                if status.navigation == navigation {
                    status.has_painted = true;
                    status.paint_requested = false;
                    notify(hwnd, id);
                }
                Ok(())
            })),
        )
        .is_err()
    {
        status.borrow_mut().has_painted = true;
        notify(hwnd, id);
    }
}

type Frames = RefCell<Vec<ICoreWebView2Frame2>>;

pub(super) unsafe fn track_frames(view: &ICoreWebView2) -> Rc<Frames> {
    let frames = Rc::new(Frames::default());
    if let Ok(view) = view.cast::<ICoreWebView2_4>() {
        let collection = Rc::downgrade(&frames);
        let _ = view.add_FrameCreated(
            &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    add_frame(&collection, args.Frame()?)?;
                }
                Ok(())
            })),
            &mut 0,
        );
    }
    frames
}

unsafe fn add_frame(collection: &Weak<Frames>, frame: ICoreWebView2Frame) -> Result<()> {
    let Some(frames) = collection.upgrade() else {
        return Ok(());
    };
    let Ok(frame2) = frame.cast::<ICoreWebView2Frame2>() else {
        return Ok(());
    };
    let key = frame2.as_raw() as usize;
    let saved = collection.clone();
    frame.add_Destroyed(
        &FrameDestroyedEventHandler::create(Box::new(move |_, _| {
            if let Some(frames) = saved.upgrade() {
                frames
                    .borrow_mut()
                    .retain(|frame| frame.as_raw() as usize != key);
            }
            Ok(())
        })),
        &mut 0,
    )?;
    frames.borrow_mut().push(frame2);
    if let Ok(frame7) = frame.cast::<ICoreWebView2Frame7>() {
        let saved = collection.clone();
        let _ = frame7.add_FrameCreated(
            &FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    add_frame(&saved, args.Frame()?)?;
                }
                Ok(())
            })),
            &mut 0,
        );
    }
    Ok(())
}
