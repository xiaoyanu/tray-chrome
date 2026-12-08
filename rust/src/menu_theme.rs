use super::*;
use std::mem::size_of;

struct Palette {
    card: COLORREF,
    accent: COLORREF,
    accent_text: COLORREF,
    text: COLORREF,
    muted: COLORREF,
    border: COLORREF,
    primary: COLORREF,
}

const fn rgb(hex: u32) -> COLORREF {
    COLORREF(((hex & 0xff) << 16) | (hex & 0xff00) | (hex >> 16))
}

// Match the menu surfaces and text colors in frontend/src/theme.css.
const LIGHT: Palette = Palette {
    card: rgb(0xffffff),
    accent: rgb(0xe8edfb),
    accent_text: rgb(0x293d83),
    text: rgb(0x202537),
    muted: rgb(0x596376),
    border: rgb(0xdce1ed),
    primary: rgb(0x3658c6),
};
const DARK: Palette = Palette {
    card: rgb(0x222936),
    accent: rgb(0x303e60),
    accent_text: rgb(0xcfdaff),
    text: rgb(0xedf0f9),
    muted: rgb(0xaab5cb),
    border: rgb(0x373f50),
    primary: rgb(0xa4b7ff),
};

struct Item {
    label: Vec<u16>,
    separator: bool,
}

struct Theme {
    dpi: i32,
    font: HFONT,
    background: HBRUSH,
    palette: Palette,
    items: Vec<Item>,
}

thread_local! {
    static THEME: RefCell<Option<Theme>> = const { RefCell::new(None) };
}

pub(super) unsafe fn begin(menu: HMENU, point: POINT) -> bool {
    let dark = APP.with(|state| {
        state
            .try_borrow()
            .ok()
            .is_some_and(|state| state.as_ref().is_some_and(|app| app.preferences.dark_theme))
    });
    if menu.is_invalid() || THEME.with(|theme| theme.borrow().is_some()) {
        return false;
    }
    let palette = if dark { DARK } else { LIGHT };
    let (_, dpi) = startup_screen(Some((point.x, point.y)));
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    let _ = SystemParametersInfoForDpi(
        SPI_GETNONCLIENTMETRICS.0,
        metrics.cbSize,
        Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
        0,
        dpi as u32,
    );
    let mut theme = Theme {
        dpi,
        font: CreateFontIndirectW(&metrics.lfMenuFont),
        background: CreateSolidBrush(palette.card),
        palette,
        items: Vec::new(),
    };
    let _ = SetMenuInfo(
        menu,
        &MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
            hbrBack: theme.background,
            ..Default::default()
        },
    );
    unsafe fn style(menu: HMENU, items: &mut Vec<Item>) {
        for index in (0..GetMenuItemCount(Some(menu))).map(|index| index as u32) {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_SUBMENU | MIIM_STRING,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, index, true, &mut info).is_err() {
                continue;
            }
            let mut label = vec![0; (info.cch as usize) + 1];
            info.cch = label.len() as u32;
            info.dwTypeData = windows::core::PWSTR(label.as_mut_ptr());
            if GetMenuItemInfoW(menu, index, true, &mut info).is_err() {
                continue;
            }
            label.truncate(info.cch as usize);
            let submenu = !info.hSubMenu.is_invalid();
            items.push(Item {
                label,
                separator: info.fType.contains(MFT_SEPARATOR),
            });
            let child = info.hSubMenu;
            info.fMask = MIIM_FTYPE | MIIM_DATA;
            info.fType |= MFT_OWNERDRAW;
            info.dwItemData = items.len();
            let _ = SetMenuItemInfoW(menu, index, true, &info);
            if submenu {
                style(child, items);
            }
        }
    }
    style(menu, &mut theme.items);
    THEME.with(|active| *active.borrow_mut() = Some(theme));
    true
}

pub(super) unsafe fn end() {
    if let Some(theme) = THEME.with(|active| active.borrow_mut().take()) {
        let _ = DeleteObject(theme.font.into());
        let _ = DeleteObject(theme.background.into());
    }
}

impl Theme {
    fn px(&self, value: i32) -> i32 {
        (value * self.dpi + 48) / 96
    }
}

pub(super) unsafe fn mnemonic(menu: HMENU, key: u16) -> Option<LRESULT> {
    let key = char::from_u32(u32::from(key))?;
    THEME.with(|active| {
        let active = active.borrow();
        let theme = active.as_ref()?;
        let mut matches = Vec::new();
        let mut highlighted = None;
        for index in (0..GetMenuItemCount(Some(menu))).map(|index| index as u32) {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_DATA | MIIM_STATE,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, index, true, &mut info).is_err() {
                continue;
            }
            if info.fState.contains(MFS_HILITE) {
                highlighted = Some(index);
            }
            if info.fState.contains(MFS_DISABLED) {
                continue;
            }
            if let Some(row) = info
                .dwItemData
                .checked_sub(1)
                .and_then(|i| theme.items.get(i))
            {
                let mut label = char::decode_utf16(row.label.iter().copied()).flatten();
                while let Some(ch) = label.next() {
                    if ch == '&' {
                        match label.next() {
                            Some('&') => continue,
                            Some(accelerator) if accelerator.eq_ignore_ascii_case(&key) => {
                                matches.push(index);
                            }
                            _ => {}
                        }
                        break;
                    }
                }
            }
        }
        let &first = matches.first()?;
        let (index, action) = if matches.len() == 1 {
            (first, MNC_EXECUTE)
        } else {
            let next = matches
                .into_iter()
                .find(|&index| highlighted.is_none_or(|i| index > i));
            (next.unwrap_or(first), MNC_SELECT)
        };
        Some(LRESULT(((action << 16) | index) as isize))
    })
}

pub(super) unsafe fn measure(hwnd: HWND, item: &mut MEASUREITEMSTRUCT) -> bool {
    THEME.with(|active| {
        let active = active.borrow();
        let Some((theme, row)) = active
            .as_ref()
            .and_then(|theme| Some((theme, theme.items.get(item.itemData.checked_sub(1)?)?)))
        else {
            return false;
        };
        let mut bounds = RECT::default();
        if !row.separator {
            let dc = GetDC(Some(hwnd));
            let previous = SelectObject(dc, theme.font.into());
            let _ = DrawTextW(
                dc,
                &mut row.label.clone(),
                &mut bounds,
                DT_CALCRECT | DT_SINGLELINE,
            );
            let _ = SelectObject(dc, previous);
            let _ = ReleaseDC(Some(hwnd), dc);
        }
        item.itemWidth = (bounds.right.min(theme.px(460)) + theme.px(52)) as u32;
        item.itemHeight = if row.separator {
            theme.px(8)
        } else {
            (bounds.bottom + theme.px(10)).max(theme.px(28))
        } as u32;
        true
    })
}

pub(super) unsafe fn draw(item: &DRAWITEMSTRUCT) -> bool {
    THEME.with(|active| {
        let active = active.borrow();
        let Some((theme, row)) = active
            .as_ref()
            .and_then(|theme| Some((theme, theme.items.get(item.itemData.checked_sub(1)?)?)))
        else {
            return false;
        };
        let dc = item.hDC;
        let saved = SaveDC(dc);
        let rect = item.rcItem;
        let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
        let disabled = item.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
        let palette = &theme.palette;
        let text_color = if disabled {
            palette.muted
        } else if selected {
            palette.accent_text
        } else {
            palette.text
        };
        let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
        SetDCBrushColor(dc, palette.card);
        FillRect(dc, &rect, brush);
        if selected && !row.separator && !disabled {
            SetDCBrushColor(dc, palette.accent);
            let _ = SelectObject(dc, GetStockObject(NULL_PEN));
            let _ = SelectObject(dc, brush.into());
            let radius = theme.px(10);
            let _ = RoundRect(
                dc,
                rect.left + theme.px(4),
                rect.top + theme.px(1),
                rect.right - theme.px(4),
                rect.bottom - theme.px(1),
                radius,
                radius,
            );
        }
        let middle = (rect.top + rect.bottom) / 2;
        if row.separator {
            SetDCBrushColor(dc, palette.border);
            FillRect(
                dc,
                &RECT {
                    left: rect.left + theme.px(8),
                    right: rect.right - theme.px(8),
                    top: middle,
                    bottom: middle + 1,
                },
                brush,
            );
        } else {
            let _ = SelectObject(dc, theme.font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, text_color);
            if item.itemState.0 & ODS_CHECKED.0 != 0 {
                SetTextColor(dc, palette.primary);
                let mut check_area = RECT {
                    left: rect.left + theme.px(5),
                    right: rect.left + theme.px(24),
                    ..rect
                };
                let _ = DrawTextW(
                    dc,
                    &mut ['✓' as u16],
                    &mut check_area,
                    DT_SINGLELINE | DT_VCENTER | DT_CENTER,
                );
                SetTextColor(dc, text_color);
            }
            let mut text = RECT {
                left: rect.left + theme.px(26),
                right: rect.right - theme.px(16),
                ..rect
            };
            let prefix = if item.itemState.0 & ODS_NOACCEL.0 != 0 {
                DT_HIDEPREFIX
            } else {
                DRAW_TEXT_FORMAT(0)
            };
            let _ = DrawTextW(
                dc,
                &mut row.label.clone(),
                &mut text,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | prefix,
            );
        }
        let _ = RestoreDC(dc, saved);
        true
    })
}
