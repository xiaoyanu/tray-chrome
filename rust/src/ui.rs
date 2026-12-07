use super::*;
use windows::Win32::UI::Controls::*;

const SS_CENTERIMAGE: u32 = 0x0000_0200;
const SS_ENDELLIPSIS: u32 = 0x0000_4000;
#[derive(Clone, Copy)]
struct Colors {
    frame: COLORREF,
    chrome: COLORREF,
    edit: COLORREF,
    text: COLORREF,
    inactive: COLORREF,
    accent: COLORREF,
    pressed: COLORREF,
    divider: COLORREF,
}

const LIGHT: Colors = Colors {
    frame: COLORREF(0xe4e4e4),
    chrome: COLORREF(0xf5f5f5),
    edit: COLORREF(0xffffff),
    text: COLORREF(0x222222),
    inactive: COLORREF(0x626262),
    accent: COLORREF(0xb45015),
    pressed: COLORREF(0xdadada),
    divider: COLORREF(0xd0d0d0),
};
const DARK: Colors = Colors {
    frame: COLORREF(0x30302d),
    chrome: COLORREF(0x3c3c3c),
    edit: COLORREF(0x494949),
    text: COLORREF(0xf2f2f2),
    inactive: COLORREF(0xc6c6c6),
    accent: COLORREF(0xf1b879),
    pressed: COLORREF(0x555555),
    divider: COLORREF(0x606060),
};

thread_local! {
    static THEME: std::cell::Cell<Colors> = const { std::cell::Cell::new(LIGHT) };
}

pub(super) fn set_theme(dark: bool) {
    THEME.set(if dark { DARK } else { LIGHT });
}

pub(super) struct Bands {
    pub edge: i32,
    pub row: i32,
    pub tab_height: i32,
    pub web_top: i32,
    pub web_bottom: i32,
    pub bottom_top: i32,
}

impl Bands {
    pub fn new(dpi: i32, height: i32, clean: bool, tabs: usize, bottom: bool) -> Self {
        let edge = 6 * dpi / 96;
        let row = 34 * dpi / 96;
        let tab_height = if !clean && tabs > 1 { 26 * dpi / 96 } else { 0 };
        let controls = if clean { 0 } else { row };
        let web_top = edge + controls + tab_height;
        let footer = if bottom && !clean { row } else { 0 };
        let bottom_top = (height - edge - footer).max(web_top);
        Self {
            edge,
            row,
            tab_height,
            web_top,
            web_bottom: bottom_top,
            bottom_top,
        }
    }
}

pub(super) struct Toolbar {
    pub address: HWND,
    pub lock: HWND,
    pub opacity: HWND,
    pub add: HWND,
    pub slider: HWND,
    pub slider_label: HWND,
    quick_panel: HWND,
    opacity_hint: HWND,
    pub find_input: HWND,
    pub find_count: HWND,
    pub find_close: HWND,
    pub find_next: HWND,
    pub find_previous: HWND,
    pub loading: HWND,
    pub link_status: HWND,
    pub more: HWND,
    pub proxy: HWND,
    external: HWND,
    mobile: HWND,
    theme: HWND,
    pub bookmarks: HWND,
    zoom: HWND,
    pub zoom_input: HWND,
    zoom_down: HWND,
    zoom_up: HWND,
    zoom_unit: HWND,
    zoom_tip: RefCell<HSTRING>,
    history: HWND,
    settings: HWND,
    drag: HWND,
    find: HWND,
    hide: HWND,
    pub(super) back: HWND,
    pub(super) forward: HWND,
    reload: HWND,
    pub pin: HWND,
    bottom_drag: HWND,
    pub(super) tooltip: HWND,
    fonts: RefCell<Fonts>,
}

pub(super) unsafe fn tooltip_tool(
    tip: HWND,
    message: u32,
    parent: HWND,
    button: HWND,
    label: PCWSTR,
) {
    if tip.is_invalid() {
        return;
    }
    let tool = TTTOOLINFOW {
        // Comctl32 v5 accepts TOOLINFO through lParam, before the v6 reserved field.
        cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd: parent,
        uId: button.0 as usize,
        lpszText: windows::core::PWSTR(label.0.cast_mut()),
        ..Default::default()
    };
    SendMessageW(
        tip,
        message,
        None,
        Some(LPARAM((&tool as *const TTTOOLINFOW) as isize)),
    );
}

impl Toolbar {
    pub unsafe fn quick_panel_has_focus(&self, anchor: HWND) -> bool {
        let focus = GetFocus();
        focus == anchor || focus == self.quick_panel || IsChild(self.quick_panel, focus).as_bool()
    }

    pub fn quick_anchor(&self, action: usize, bottom: &[usize]) -> HWND {
        if bottom.contains(&action) {
            if action == ZOOM {
                self.zoom
            } else {
                self.opacity
            }
        } else {
            self.more
        }
    }

    pub unsafe fn create(hwnd: HWND, instance: HINSTANCE) -> Result<Self> {
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES | ICC_WIN95_CLASSES,
        });
        let button =
            |label, id| control(hwnd, instance, w!("BUTTON"), label, id, BS_OWNERDRAW as u32);
        let quick_panel = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            w!("STATIC"),
            None,
            WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            0,
            0,
            0,
            0,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )?;
        let quick_button = |label, id| {
            control(
                quick_panel,
                instance,
                w!("BUTTON"),
                label,
                id,
                BS_OWNERDRAW as u32,
            )
        };
        let quick_label = |label| {
            control(
                quick_panel,
                instance,
                w!("STATIC"),
                label,
                0,
                SS_CENTERIMAGE,
            )
        };
        let _ = SetWindowSubclass(quick_panel, Some(quick_panel_proc), 0, hwnd.0 as usize);
        let mut toolbar = Self {
            address: control(
                hwnd,
                instance,
                w!("EDIT"),
                w!(""),
                ADDRESS,
                ES_AUTOHSCROLL as u32,
            )?,
            lock: button(w!("锁定窗口"), LOCK)?,
            opacity: button(w!("100%"), OPACITY)?,
            slider: control(
                quick_panel,
                instance,
                TRACKBAR_CLASSW,
                w!("窗口不透明度"),
                SLIDER,
                TBS_NOTICKS,
            )?,
            slider_label: quick_label(w!("窗口不透明度"))?,
            quick_panel,
            opacity_hint: quick_label(w!("0% 收起窗口"))?,
            add: button(w!("新建标签页"), NEW)?,
            more: button(w!("更多"), MORE)?,
            bookmarks: button(w!("收藏夹"), BOOKMARKS)?,
            zoom: button(w!("缩放"), ZOOM)?,
            zoom_input: control(
                quick_panel,
                instance,
                w!("EDIT"),
                w!("80"),
                ZOOM_INPUT,
                (ES_AUTOHSCROLL | ES_CENTER) as u32,
            )?,
            zoom_down: quick_button(w!("−"), ZOOM_DOWN)?,
            zoom_up: quick_button(w!("+"), ZOOM_UP)?,
            zoom_unit: quick_label(w!("%"))?,
            zoom_tip: RefCell::new(HSTRING::new()),
            history: button(w!("历史记录"), HISTORY)?,
            settings: button(w!("设置"), SETTINGS)?,
            drag: button(w!("拖动窗口"), DRAG)?,
            find: button(w!("页内查找"), FIND)?,
            hide: button(w!("收起到托盘"), HIDE)?,
            back: button(w!("后退"), BACK)?,
            forward: button(w!("前进"), FORWARD)?,
            reload: button(w!("刷新"), RELOAD)?,
            pin: button(w!("窗口置顶"), PIN)?,
            bottom_drag: button(w!("移动窗口"), DRAG)?,
            find_input: control(
                hwnd,
                instance,
                w!("EDIT"),
                w!(""),
                FIND_INPUT,
                WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
            )?,
            find_count: control(hwnd, instance, w!("STATIC"), w!(""), 0, SS_CENTERIMAGE)?,
            find_close: button(w!("关闭查找"), FIND_CLOSE)?,
            find_next: button(w!("下一个结果"), FIND_NEXT)?,
            find_previous: button(w!("上一个结果"), FIND_PREVIOUS)?,
            loading: control(
                hwnd,
                instance,
                w!("STATIC"),
                w!(""),
                0,
                SS_CENTERIMAGE | SS_ENDELLIPSIS,
            )?,
            link_status: control(
                hwnd,
                instance,
                w!("STATIC"),
                w!(""),
                0,
                SS_CENTERIMAGE | SS_ENDELLIPSIS,
            )?,
            proxy: button(w!("代理"), PROXY_MENU)?,
            external: button(w!("用默认浏览器打开"), OPEN_EXTERNAL)?,
            mobile: button(w!("手机 / 桌面模式"), MOBILE)?,
            theme: button(w!("黑白模式"), DARK_THEME)?,
            tooltip: HWND::default(),
            fonts: RefCell::new(Fonts::default()),
        };
        let _ = SetWindowSubclass(toolbar.drag, Some(drag_proc), DRAG, hwnd.0 as usize);
        let _ = SetWindowSubclass(toolbar.bottom_drag, Some(drag_proc), DRAG, hwnd.0 as usize);
        for (button, action) in [(toolbar.back, BACK), (toolbar.forward, FORWARD)] {
            let _ = SetWindowSubclass(button, Some(navigation_button), action, hwnd.0 as usize);
        }
        for control in [
            quick_panel,
            toolbar.slider,
            toolbar.zoom_input,
            toolbar.zoom_down,
            toolbar.zoom_up,
        ] {
            let _ = SetWindowSubclass(control, Some(quick_focus_proc), 0, hwnd.0 as usize);
        }
        SendMessageW(
            toolbar.address,
            EM_SETMARGINS,
            Some(WPARAM(3)),
            Some(LPARAM(6 | (6 << 16))),
        );
        SendMessageW(
            toolbar.address,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(w!("搜索或输入网址").0 as isize)),
        );
        SendMessageW(toolbar.zoom_input, EM_SETLIMITTEXT, Some(WPARAM(10)), None);
        SendMessageW(toolbar.find_input, EM_SETLIMITTEXT, Some(WPARAM(512)), None);
        SendMessageW(
            toolbar.find_input,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(w!("在网页中查找").0 as isize)),
        );
        SendMessageW(
            toolbar.slider,
            TBM_SETRANGEMAX,
            Some(WPARAM(0)),
            Some(LPARAM(100)),
        );
        SendMessageW(
            toolbar.slider,
            TBM_SETPAGESIZE,
            Some(WPARAM(0)),
            Some(LPARAM(10)),
        );
        toolbar.tooltip = toolbar.add_tooltips(hwnd, instance);
        Ok(toolbar)
    }

    unsafe fn add_tooltips(&self, parent: HWND, instance: HINSTANCE) -> HWND {
        let Ok(tip) = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            None,
            WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            Some(instance),
            None,
        ) else {
            return HWND::default();
        };
        let width = GetDpiForWindow(parent).max(96) * 480 / 96;
        SendMessageW(tip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(width as isize)));
        for (button, label) in [
            (self.drag, w!("拖动窗口")),
            (self.find, w!("页内查找 (Ctrl+F)")),
            (self.find_close, w!("关闭 (Esc)")),
            (self.find_next, w!("下一个 (Enter / F3)")),
            (self.find_previous, w!("上一个 (Shift+Enter / Shift+F3)")),
            (self.lock, w!("锁定 / 解锁窗口")),
            (self.hide, w!("收起到托盘")),
            (self.add, w!("新建标签页 (Ctrl+T)")),
            (self.back, w!("后退 (Alt+←)，右键查看历史")),
            (self.forward, w!("前进 (Alt+→)，右键查看历史")),
            (self.reload, w!("刷新 (Ctrl+R)")),
            (self.pin, w!("窗口置顶")),
            (self.opacity, w!("窗口不透明度")),
            (self.more, w!("更多")),
            (self.external, w!("用默认浏览器打开")),
            (self.mobile, w!("手机 / 桌面模式")),
            (self.theme, w!("黑白模式")),
            (self.proxy, w!("代理")),
            (self.bookmarks, w!("收藏夹")),
            (self.history, w!("历史记录 (Ctrl+H)")),
            (self.zoom, w!("调整网页缩放比例")),
            (self.zoom_input, w!("缩放百分比（30–300）")),
            (self.zoom_down, w!("缩小")),
            (self.zoom_up, w!("放大")),
            (self.settings, w!("设置 (Ctrl+Shift+,)")),
            (self.bottom_drag, w!("拖动窗口")),
        ] {
            tooltip_tool(tip, TTM_ADDTOOLW, parent, button, label);
        }
        tip
    }

    pub unsafe fn update_zoom_tip(&self, parent: HWND, percent: &str) {
        let label = HSTRING::from(format!("调整缩放比例（{percent}%）"));
        let mut current = self.zoom_tip.borrow_mut();
        if *current != label {
            tooltip_tool(
                self.tooltip,
                TTM_UPDATETIPTEXTW,
                parent,
                self.zoom,
                PCWSTR(label.as_ptr()),
            );
            *current = label;
        }
    }

    pub unsafe fn update_fonts(&self, dpi: i32) {
        let mut fonts = self.fonts.borrow_mut();
        if fonts.dpi == dpi {
            return;
        }
        let next = Fonts {
            dpi,
            normal: make_font("Segoe UI", 12 * dpi / 96, FW_NORMAL),
            selected: make_font("Segoe UI", 12 * dpi / 96, FW_SEMIBOLD),
            icons: make_font("Segoe MDL2 Assets", 14 * dpi / 96, FW_NORMAL),
        };
        for control in [
            self.address,
            self.slider_label,
            self.opacity_hint,
            self.zoom_input,
            self.zoom_unit,
            self.loading,
            self.link_status,
            self.find_input,
            self.find_count,
        ] {
            if !next.normal.is_invalid() {
                SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(next.normal.0 as usize)),
                    None,
                );
            }
        }
        *fonts = next;
    }

    pub unsafe fn arrange(&self, width: i32, bands: &Bands, app: &App, bottom: &[usize]) {
        let clean = app.clean;
        let edge = bands.edge;
        let row = bands.row;
        let right = width - edge;
        let more_top = bottom.is_empty();
        let has_more = bottom.len() < preferences::TOOLBAR_ITEMS.len();
        let top_buttons = if more_top { 5 } else { 4 };
        for (button, x, y, w, h) in [
            (self.drag, edge, edge, row, row),
            (self.find, edge + row, edge, row, row),
            (
                self.address,
                edge + row * 2,
                edge + row / 5,
                (width - 2 * edge - top_buttons * row).max(1),
                row * 3 / 5,
            ),
            (
                self.lock,
                right - if more_top { 3 } else { 2 } * row,
                edge,
                row,
                row,
            ),
            (self.hide, right - row, edge, row, row),
        ] {
            place(button, !clean, x, y, w, h);
        }
        let buttons = [
            self.back,
            self.forward,
            self.reload,
            self.bookmarks,
            self.history,
            self.pin,
            self.zoom,
            self.opacity,
            self.external,
            self.mobile,
            self.theme,
            self.proxy,
            self.settings,
        ];
        let slots = bottom.len() as i32 + i32::from(has_more);
        let slot = row.min(((width - 2 * edge) / slots.max(1)).max(1));
        let mut x = edge;
        for ((_, command), button) in preferences::TOOLBAR_ITEMS.into_iter().zip(buttons) {
            let show = !clean && bottom.contains(&command);
            place(button, show, x, bands.bottom_top, slot, row);
            if show {
                x += slot;
            }
        }
        let (more_x, more_y) = if more_top {
            (right - row * 2, edge)
        } else {
            (x, bands.bottom_top)
        };
        place(
            self.more,
            !clean && has_more,
            more_x,
            more_y,
            if more_top { row } else { slot },
            row,
        );
        place(
            self.bottom_drag,
            !clean && !more_top && right - (edge + slots * slot) >= row,
            right - row,
            bands.bottom_top,
            row,
            row,
        );
    }

    pub unsafe fn arrange_quick_panel(&self, app: &App, client: RECT, bottom: &[usize], dpi: i32) {
        let preview = app.opacity_preview.is_some();
        let zoom = app.zoom_open;
        if app.clean || app.locked || !app.visible || !(preview || zoom) {
            let _ = ShowWindow(self.quick_panel, SW_HIDE);
            return;
        }
        let px = |value| value * dpi / 96;
        let edge = px(6);
        let action = if zoom { ZOOM } else { OPACITY };
        let mut anchor = RECT::default();
        if GetWindowRect(self.quick_anchor(action, bottom), &mut anchor).is_err() {
            return;
        }
        let mut top = POINT {
            x: anchor.left,
            y: anchor.top,
        };
        let _ = ScreenToClient(app.hwnd, &mut top);
        let width = px(if zoom { 160 } else { 216 });
        let height = px(if zoom { 44 } else { 74 });
        let left = top.x.clamp(edge, (client.right - edge - width).max(edge));
        let y = if bottom.is_empty() {
            top.y + anchor.bottom - anchor.top + px(3)
        } else {
            top.y - height - px(3)
        };
        let y = y.clamp(edge, (client.bottom - edge - height).max(edge));
        place(self.zoom_down, zoom, px(8), px(6), px(30), px(32));
        place(self.zoom_input, zoom, px(40), px(11), px(54), px(22));
        place(self.zoom_unit, zoom, px(98), px(6), px(18), px(32));
        place(self.zoom_up, zoom, px(122), px(6), px(30), px(32));
        place(
            self.slider_label,
            preview,
            px(10),
            px(5),
            width - px(20),
            px(20),
        );
        place(self.slider, preview, px(8), px(25), width - px(16), px(27));
        place(
            self.opacity_hint,
            preview,
            px(10),
            px(52),
            width - px(20),
            px(18),
        );
        let _ = SetWindowPos(
            self.quick_panel,
            Some(HWND_TOP),
            left,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

unsafe extern "system" fn quick_panel_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    parent: usize,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            let colors = THEME.get();
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            fill(dc, &rect, colors.divider);
            let _ = InflateRect(&mut rect, -1, -1);
            fill(dc, &rect, colors.chrome);
            let _ = EndPaint(hwnd, &paint);
            LRESULT(0)
        }
        WM_COMMAND | WM_HSCROLL | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_DRAWITEM => {
            SendMessageW(HWND(parent as *mut _), msg, Some(wparam), Some(lparam))
        }
        _ => DefSubclassProc(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn quick_focus_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    parent: usize,
) -> LRESULT {
    if msg == WM_KILLFOCUS {
        let _ = PostMessageW(
            Some(HWND(parent as *mut _)),
            QUICK_FOCUS_CHANGED,
            WPARAM(0),
            LPARAM(0),
        );
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

#[derive(Default)]
struct Fonts {
    dpi: i32,
    normal: HFONT,
    selected: HFONT,
    icons: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [self.normal, self.selected, self.icons] {
            if !font.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
        }
    }
}

unsafe fn make_font(face: &str, height: i32, weight: FONT_WEIGHT) -> HFONT {
    let mut logfont = LOGFONTW {
        lfHeight: -height,
        lfWeight: weight.0 as i32,
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (slot, value) in logfont.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *slot = value;
    }
    CreateFontIndirectW(&logfont)
}

pub(super) unsafe fn place(hwnd: HWND, show: bool, x: i32, y: i32, w: i32, h: i32) {
    if show {
        let _ = MoveWindow(hwnd, x, y, w.max(1), h.max(1), true);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    } else {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

pub(super) unsafe fn control(
    hwnd: HWND,
    instance: HINSTANCE,
    class: PCWSTR,
    label: PCWSTR,
    id: usize,
    flags: u32,
) -> Result<HWND> {
    let handle = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        label,
        WS_CHILD | WS_TABSTOP | WINDOW_STYLE(flags),
        0,
        0,
        1,
        1,
        Some(hwnd),
        Some(HMENU(id as *mut _)),
        Some(instance),
        None,
    )?;
    let font = GetStockObject(DEFAULT_GUI_FONT);
    SendMessageW(
        handle,
        WM_SETFONT,
        Some(WPARAM(font.0 as usize)),
        Some(LPARAM(1)),
    );
    Ok(handle)
}

unsafe extern "system" fn navigation_button(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    action: usize,
    owner: usize,
) -> LRESULT {
    if matches!(msg, WM_RBUTTONUP | WM_CONTEXTMENU) {
        let _ = PostMessageW(
            Some(HWND(owner as *mut _)),
            navigation_history::REQUEST,
            WPARAM(action),
            LPARAM(0),
        );
        return LRESULT(0);
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

unsafe extern "system" fn drag_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    if msg == WM_RBUTTONDOWN {
        let _ = ReleaseCapture();
        let _ = PostMessageW(
            Some(HWND(data as *mut _)),
            WM_SYSCOMMAND,
            WPARAM(SC_SIZE as usize | WMSZ_BOTTOMRIGHT as usize),
            LPARAM(0),
        );
        return LRESULT(0);
    }
    if msg == WM_LBUTTONDOWN {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let packed = (point.x as u16 as u32) | (u32::from(point.y as u16) << 16);
        let _ = ReleaseCapture();
        let _ = PostMessageW(
            Some(HWND(data as *mut _)),
            WM_NCLBUTTONDOWN,
            WPARAM(HTCAPTION as usize),
            LPARAM(packed as isize),
        );
        return LRESULT(0);
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

pub(super) unsafe fn hit_test(hwnd: HWND, lparam: LPARAM) -> LRESULT {
    let mut area = RECT::default();
    let _ = GetWindowRect(hwnd, &mut area);
    let x = lparam.0 as i16 as i32;
    let y = (lparam.0 >> 16) as i16 as i32;
    let edge = 6 * GetDpiForWindow(hwnd).max(96) as i32 / 96;
    let clean = APP.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|state| state.as_ref().map(|app| app.clean))
            .unwrap_or(false)
    });
    let middle = (area.right - area.left) / 3;
    if clean && y < area.top + edge && x >= area.left + middle && x < area.right - middle {
        return LRESULT(HTCAPTION as isize);
    }
    let hit = match (
        x < area.left + edge,
        x >= area.right - edge,
        y < area.top + edge,
        y >= area.bottom - edge,
    ) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, _, _, _) => HTLEFT,
        (_, true, _, _) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => HTCLIENT,
    };
    LRESULT(hit as isize)
}

pub(super) unsafe fn shape(hwnd: HWND, radius: u8) {
    if radius == 0 {
        SetWindowRgn(hwnd, None, true);
        return;
    }
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let corner = (i32::from(radius) * 2 * GetDpiForWindow(hwnd).max(96) as i32 / 96)
        .min(client.right.min(client.bottom).max(1));
    let region = CreateRoundRectRgn(0, 0, client.right + 1, client.bottom + 1, corner, corner);
    if !region.is_invalid() && SetWindowRgn(hwnd, Some(region), true) == 0 {
        let _ = DeleteObject(HGDIOBJ(region.0));
    }
}

unsafe fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
    let brush = CreateSolidBrush(color);
    FillRect(dc, rect, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
}

pub(super) unsafe fn erase(hwnd: HWND, dc: HDC) {
    let colors = THEME.get();
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    fill(dc, &client, colors.chrome);
    let edge = 6 * GetDpiForWindow(hwnd).max(96) as i32 / 96;
    let bounds = [
        RECT {
            bottom: edge,
            ..client
        },
        RECT {
            top: client.bottom - edge,
            ..client
        },
        RECT {
            right: edge,
            ..client
        },
        RECT {
            left: client.right - edge,
            ..client
        },
    ];
    for rect in bounds {
        fill(dc, &rect, colors.frame);
    }
}

pub(super) unsafe fn control_colors(dc: HDC, edit: bool) -> LRESULT {
    let colors = THEME.get();
    let color = if edit { colors.edit } else { colors.chrome };
    SetTextColor(dc, colors.text);
    SetBkColor(dc, color);
    SetDCBrushColor(dc, color);
    LRESULT(GetStockObject(DC_BRUSH).0 as isize)
}

#[derive(Clone, Copy, Default)]
struct DrawState {
    active_tab: Option<usize>,
    locked: bool,
    pinned: bool,
    mobile: bool,
    dark: bool,
    proxy: bool,
    normal_font: HFONT,
    selected_font: HFONT,
    icon_font: HFONT,
}

impl DrawState {
    fn from_app(app: &App) -> Self {
        let fonts = app.toolbar.fonts.borrow();
        Self {
            active_tab: app.active_tab_id(),
            locked: app.locked,
            pinned: app.pinned,
            mobile: app.preferences.mobile,
            dark: app.preferences.dark_theme,
            proxy: app.preferences.proxy.enabled,
            normal_font: fonts.normal,
            selected_font: fonts.selected,
            icon_font: fonts.icons,
        }
    }
}

thread_local! {
    static ANIMATION_DRAW_STATE: std::cell::Cell<Option<DrawState>> = const { std::cell::Cell::new(None) };
}

pub(super) unsafe fn animate_window(app: &App, flags: ANIMATE_WINDOW_FLAGS) -> bool {
    // AnimateWindow sends WM_DRAWITEM while the caller still has APP mutably borrowed.
    let previous = ANIMATION_DRAW_STATE.replace(Some(DrawState::from_app(app)));
    let shown = AnimateWindow(app.hwnd, 150, AW_SLIDE | flags).is_ok();
    ANIMATION_DRAW_STATE.set(previous);
    shown
}

pub(super) unsafe fn draw(item: &DRAWITEMSTRUCT) {
    let colors = THEME.get();
    let id = item.CtlID as usize;
    let dc = item.hDC;
    let state = ANIMATION_DRAW_STATE
        .get()
        .or_else(|| {
            APP.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|state| state.as_ref().map(DrawState::from_app))
            })
        })
        .unwrap_or_default();
    let active = state.active_tab == Some(id);
    let pushed = (item.itemState.0 & ODS_SELECTED.0) != 0;
    let focus = (item.itemState.0 & ODS_FOCUS.0) != 0;
    fill(
        dc,
        &item.rcItem,
        if pushed {
            colors.pressed
        } else {
            colors.chrome
        },
    );
    let text_color = if (id == PIN && state.pinned)
        || (id == LOCK && state.locked)
        || (id == PROXY_MENU && state.proxy)
    {
        colors.accent
    } else if id >= TAB_BUTTON && !active {
        colors.inactive
    } else {
        colors.text
    };
    let (glyph, fallback) = match id {
        DRAG => (0xe700, "☰"),
        FIND => (0xe721, "⌕"),
        LOCK if state.locked => (0xe72e, "●"),
        LOCK => (0xe785, "○"),
        HIDE | FIND_CLOSE => (0xe711, "×"),
        FIND_PREVIOUS => (0xe70e, "↑"),
        FIND_NEXT => (0xe70d, "↓"),
        NEW => (0xe710, "+"),
        BACK => (0xe72b, "‹"),
        FORWARD => (0xe72a, "›"),
        RELOAD => (0xe72c, "⟳"),
        PIN => (0xe718, "↑"),
        MORE => (0xe712, "…"),
        BOOKMARKS => (0xe734, "★"),
        HISTORY => (0xe81c, "◷"),
        ZOOM => (0xe71e, "⌕"),
        SETTINGS => (0xe713, "⚙"),
        OPEN_EXTERNAL => (0xe8a7, "↗"),
        MOBILE if state.mobile => (0xe8ea, "▯"),
        MOBILE => (0xe7f4, "▭"),
        DARK_THEME if state.dark => (0xe708, "☾"),
        DARK_THEME => (0xe706, "☼"),
        PROXY_MENU => (0xe774, "◎"),
        _ => (0, ""),
    };
    let mut buffer = [0u16; 128];
    let (len, font) = if glyph == 0 {
        (
            GetWindowTextW(item.hwndItem, &mut buffer).max(0) as usize,
            if active {
                state.selected_font
            } else {
                state.normal_font
            },
        )
    } else {
        buffer[0] = if state.icon_font.is_invalid() {
            fallback.encode_utf16().next().unwrap_or(0)
        } else {
            glyph
        };
        (1, state.icon_font)
    };
    let saved = SaveDC(dc);
    if !font.is_invalid() {
        SelectObject(dc, HGDIOBJ(font.0));
    } else {
        SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
    }
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, text_color);
    let mut rect = item.rcItem;
    if id >= TAB_BUTTON {
        rect.left += 6;
        rect.right -= 8;
        let sep = RECT {
            left: item.rcItem.right - 1,
            top: rect.top + 5,
            right: item.rcItem.right,
            bottom: rect.bottom - 5,
        };
        fill(dc, &sep, colors.divider);
    }
    DrawTextW(
        dc,
        &mut buffer[..len],
        &mut rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    if focus {
        let mut focus_rect = item.rcItem;
        let _ = InflateRect(&mut focus_rect, -2, -2);
        let _ = DrawFocusRect(dc, &focus_rect);
    }
    let _ = RestoreDC(dc, saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_bands_follow_tab_count_and_clean_mode() {
        let single = Bands::new(96, 400, false, 1, true);
        let multiple = Bands::new(96, 400, false, 2, true);
        let clean = Bands::new(96, 400, true, 2, true);
        assert!(single.web_top > clean.web_top);
        assert_eq!(multiple.web_top - single.web_top, multiple.tab_height);
        let toolbar_empty = Bands::new(96, 400, false, 2, false);
        assert_eq!(toolbar_empty.web_bottom, multiple.web_bottom + multiple.row);
        assert!(clean.web_bottom > single.web_bottom);
        assert_eq!(
            Bands::new(144, 600, false, 2, true).web_top,
            multiple.web_top * 3 / 2
        );
    }
}
