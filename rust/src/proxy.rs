use super::*;
use preferences::Proxy;
use webview2_com::{
    BrowserProcessExitedEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2Environment5,
};
use windows::core::Interface;

pub(super) const RESTART_TIMER: usize = 43;

pub(super) struct Restart {
    environment: ICoreWebView2Environment5,
    token: i64,
    pub targets: Vec<String>,
    pub active: usize,
    proxy: Proxy,
}

impl App {
    pub(super) fn proxy_pending(&self) -> bool {
        self.preferences.proxy.active() != self.running_proxy.active()
    }

    pub(super) unsafe fn begin_proxy_restart(&mut self) -> Result<()> {
        if self.proxy_restart.is_some() || self.group_switch {
            return Ok(());
        }
        let proxy = Proxy::parse(
            self.preferences.proxy.enabled,
            &self.preferences.proxy.address,
        )
        .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
        let Some(environment) = &self.environment else {
            return Err(Error::new(E_FAIL, "浏览器尚未就绪"));
        };
        if self.tabs.iter().all(|tab| tab.controller.is_none()) {
            return Err(Error::new(E_FAIL, "网页标签尚未就绪"));
        }
        let environment = environment.cast::<ICoreWebView2Environment5>()?;
        let mut token = 0;
        let hwnd = self.hwnd;
        environment.add_BrowserProcessExited(
            &BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
                PostMessageW(Some(hwnd), PROXY_EXITED, WPARAM(0), LPARAM(0))
            })),
            &mut token,
        )?;
        if SetTimer(Some(hwnd), RESTART_TIMER, 6000, None) == 0 {
            let _ = environment.remove_BrowserProcessExited(token);
            return Err(Error::from_thread());
        }
        let targets = self.tabs.iter().map(Tab::session_url).collect();
        self.proxy_restart = Some(Restart {
            environment,
            token,
            targets,
            active: self.active,
            proxy,
        });
        self.reset_find();
        basic_auth::cancel(self.hwnd);
        tray_menu::close(self.hwnd);
        manager::close_all();
        self.dismiss_chrome();
        self.chrome.close_view();
        self.environment = None;
        for tab in self.tabs.drain(..) {
            tab.close();
        }
        self.active = 0;
        self.layout();
        Ok(())
    }
}

pub(super) unsafe fn finish_restart(hwnd: HWND, browser_exited: bool) -> Result<()> {
    let Some((restart, profile, running_proxy)) = APP.with(|state| {
        let mut state = state.borrow_mut();
        let app = state.as_mut()?;
        let restart = app.proxy_restart.take()?;
        if browser_exited {
            app.running_proxy = restart.proxy.clone();
        }
        Some((restart, app.profile.clone(), app.running_proxy.clone()))
    }) else {
        return Ok(());
    };
    let _ = KillTimer(Some(hwnd), RESTART_TIMER);
    let _ = restart
        .environment
        .remove_BrowserProcessExited(restart.token);
    drop(restart.environment);
    browser::begin(
        hwnd,
        &profile,
        restart.targets,
        restart.active,
        running_proxy.active(),
    )?;
    if browser_exited {
        Ok(())
    } else {
        Err(Error::new(E_FAIL, "WebView2 未能及时释放共享浏览器数据，已按原代理配置恢复。请关闭共享此数据的其他 TrayChrome 实例后重试。"))
    }
}
