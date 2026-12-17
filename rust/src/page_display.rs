use super::*;
use std::rc::Rc;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, ExecuteScriptCompletedHandler,
    Microsoft::Web::WebView2::Win32::*,
};
use windows::core::Interface;

pub(super) fn set_webview_color_scheme(view: &tauri::Webview, dark: bool) {
    if let Err(error) = view.with_webview(move |view| {
        if let Err(error) = unsafe { set_color_scheme(&view.controller(), dark) } {
            diagnostics::write(format_args!("Unable to set WebView color scheme: {error}"));
        }
    }) {
        diagnostics::write(format_args!(
            "Unable to access WebView for theme update: {error}"
        ));
    }
}

pub(super) unsafe fn apply_theme(controller: &ICoreWebView2Controller, dark: bool) -> Result<()> {
    set_color_scheme(controller, dark)?;
    let shade = if dark { 0x2d } else { 0xff };
    controller
        .cast::<ICoreWebView2Controller2>()?
        .SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
            A: 255,
            R: shade,
            G: shade,
            B: shade,
        })
}

pub(super) unsafe fn set_color_scheme(
    controller: &ICoreWebView2Controller,
    dark: bool,
) -> Result<()> {
    let scheme = if dark {
        COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
    } else {
        COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT
    };
    controller
        .CoreWebView2()?
        .cast::<ICoreWebView2_13>()?
        .Profile()?
        .SetPreferredColorScheme(scheme)
}

const MOBILE_UA: PCWSTR = w!("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1");
const MOBILE: [(PCWSTR, PCWSTR); 3] = [
    (
        w!("Emulation.setDeviceMetricsOverride"),
        w!(r#"{"width":0,"height":0,"deviceScaleFactor":0,"mobile":true}"#),
    ),
    (
        w!("Emulation.setTouchEmulationEnabled"),
        w!(r#"{"enabled":true,"maxTouchPoints":1}"#),
    ),
    (
        w!("Emulation.setEmitTouchEventsForMouse"),
        w!(r#"{"enabled":true,"configuration":"mobile"}"#),
    ),
];
const DESKTOP: [(PCWSTR, PCWSTR); 3] = [
    (
        w!("Emulation.setEmitTouchEventsForMouse"),
        w!(r#"{"enabled":false}"#),
    ),
    (
        w!("Emulation.setTouchEmulationEnabled"),
        w!(r#"{"enabled":false}"#),
    ),
    (w!("Emulation.clearDeviceMetricsOverride"), w!("{}")),
];

pub(super) unsafe fn mode(
    view: &ICoreWebView2,
    mobile: bool,
    desktop_ua: &HSTRING,
    hwnd: HWND,
    ready: impl FnOnce() + 'static,
) -> Result<()> {
    let settings = view.Settings()?.cast::<ICoreWebView2Settings2>()?;
    if mobile {
        settings.SetUserAgent(MOBILE_UA)?;
    } else {
        settings.SetUserAgent(desktop_ua)?;
    }
    let commands = if mobile { &MOBILE } else { &DESKTOP };
    // Chromium may process concurrent CDP requests out of order.
    send_mode_command(view, commands, hwnd, Rc::new(RefCell::new(Some(ready))));
    Ok(())
}

unsafe fn send_mode_command(
    view: &ICoreWebView2,
    commands: &'static [(PCWSTR, PCWSTR)],
    hwnd: HWND,
    ready: Rc<RefCell<Option<impl FnOnce() + 'static>>>,
) {
    let Some((&(method, args), rest)) = commands.split_first() else {
        if let Some(ready) = ready.borrow_mut().take() {
            ready();
        }
        return;
    };
    let next = view.clone();
    let callback = ready.clone();
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
        if let Err(error) = result {
            show_error(hwnd, &error);
        }
        send_mode_command(&next, rest, hwnd, callback);
        Ok(())
    }));
    if let Err(error) = view.CallDevToolsProtocolMethod(method, args, &handler) {
        show_error(hwnd, &error);
        send_mode_command(view, rest, hwnd, ready);
    }
}

pub(super) unsafe fn zoom(
    controller: &ICoreWebView2Controller,
    view: &ICoreWebView2,
    mobile: bool,
    factor: f64,
) -> Result<()> {
    controller.SetZoomFactor(if mobile { 1.0 } else { factor })?;
    let css = if mobile { factor } else { 1.0 };
    let script = format!(
        r#"(() => {{
            const key = Symbol.for('TrayChrome.PageZoom');
            const factor = {css};
            let sheet = document[key];
            if (factor === 1) {{
                if (sheet) {{
                    document.adoptedStyleSheets = document.adoptedStyleSheets.filter(item => item !== sheet);
                    delete document[key];
                }}
                return;
            }}
            if (!sheet) {{
                sheet = new CSSStyleSheet();
                document[key] = sheet;
            }}
            sheet.replaceSync(`:root {{ zoom: ${{factor}} !important; }}`);
            if (!document.adoptedStyleSheets.includes(sheet)) document.adoptedStyleSheets.push(sheet);
        }})();"#
    );
    view.ExecuteScript(
        &HSTRING::from(script),
        &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
    )
}
