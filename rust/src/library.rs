use super::*;
use std::path::Path;
use tray_menu::Item;

const DYNAMIC: usize = 0x7100;
const HOME: &str = preferences::START_PAGE;

struct MenuBookmark {
    id: Option<String>,
    name: String,
    url: String,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BookmarkOperation {
    Open,
    Edit,
    Delete,
}

fn snapshot() -> Option<PathBuf> {
    APP.with(|state| {
        let state = state.try_borrow().ok()?;
        let app = state.as_ref()?;
        Some(app.data_root.clone())
    })
}

fn append_bookmarks(nodes: &Value, bookmarks: &mut Vec<MenuBookmark>, depth: usize) -> Vec<Item> {
    if depth >= 36 {
        return Vec::new();
    }
    let mut items = Vec::new();
    if let Some(nodes) = nodes.as_array() {
        for node in nodes {
            if bookmarks.len() >= 4096 {
                break;
            }
            let name = node["name"].as_str().unwrap_or_default();
            if node["type"] == "folder" {
                let mut children = append_bookmarks(&node["children"], bookmarks, depth + 1);
                if children.is_empty() {
                    children.push(Item::command("空文件夹", 0));
                }
                items.push(Item::Submenu {
                    label: name.to_owned(),
                    items: children,
                });
            } else if let Some(url) = node["url"].as_str().filter(|url| data::is_http_url(url)) {
                let id = node["id"].as_str().map(str::to_owned);
                items.push(Item::bookmark(
                    name.to_owned(),
                    DYNAMIC + bookmarks.len(),
                    id.is_some(),
                ));
                bookmarks.push(MenuBookmark {
                    id,
                    name: name.to_owned(),
                    url: url.to_owned(),
                });
            }
        }
    }
    items
}

fn bookmark_entries(root: &Path) -> (Vec<Item>, Vec<MenuBookmark>) {
    let mut bookmarks = Vec::new();
    let mut items = vec![
        Item::command("添加到收藏夹", ADD_BOOKMARK),
        Item::command("书签管理器", BOOKMARK_MANAGER),
    ];
    if let Ok(tree) = bookmarks::handle(root, "list", &Value::Null) {
        if tree.as_array().is_some_and(|nodes| !nodes.is_empty()) {
            items.push(Item::Separator);
            items.extend(append_bookmarks(&tree, &mut bookmarks, 0));
        }
    }
    (items, bookmarks)
}

pub(super) unsafe fn pick(
    hwnd: HWND,
    menu: HMENU,
    point: POINT,
    flags: TRACK_POPUP_MENU_FLAGS,
) -> usize {
    let selected = corners::menu(|| {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | flags,
            point.x,
            point.y,
            Some(0),
            hwnd,
            None,
        )
    });
    let _ = DestroyMenu(menu);
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    selected.0.max(0) as usize
}

pub(super) unsafe fn pick_themed(
    hwnd: HWND,
    menu: HMENU,
    point: POINT,
    flags: TRACK_POPUP_MENU_FLAGS,
) -> usize {
    let theme = menu_theme::begin(menu, point);
    let command = pick(hwnd, menu, point, flags);
    if theme {
        menu_theme::end();
    }
    command
}

unsafe fn delete_bookmark(hwnd: HWND, root: &Path, item: &MenuBookmark) {
    let Some(id) = &item.id else { return };
    let prompt = HSTRING::from(format!("确定要删除收藏夹 \"{}\" 吗？", item.name));
    if corners::message_box(
        Some(hwnd),
        &prompt,
        w!("删除收藏夹"),
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
    ) == IDYES
    {
        let expected = json!({"id":id,"type":"url","name":item.name,"url":item.url});
        match bookmarks::handle(root, "delete", &json!({"id":id,"expected":expected})) {
            Ok(_) => manager::bookmarks_changed(root),
            Err(error) => show_error(hwnd, &Error::new(E_FAIL, error.to_string())),
        }
    }
}

fn find_bookmark<'a>(entries: &'a Value, id: &str) -> Option<&'a Value> {
    entries.as_array()?.iter().find_map(|node| {
        if node["id"].as_str() == Some(id) {
            Some(node)
        } else {
            find_bookmark(&node["children"], id)
        }
    })
}

pub(super) unsafe fn bookmark_item(hwnd: HWND, id: &str, operation: BookmarkOperation) {
    let selected = APP.with(|state| {
        let state = state.borrow();
        let app = state.as_ref()?;
        let node = find_bookmark(app.bookmark_sheet.as_ref()?, id)?;
        let url = node["url"].as_str().filter(|url| data::is_http_url(url))?;
        Some((
            app.data_root.clone(),
            MenuBookmark {
                id: Some(id.to_owned()),
                name: node["name"].as_str().unwrap_or_default().to_owned(),
                url: url.to_owned(),
            },
        ))
    });
    let Some((root, item)) = selected else {
        return;
    };
    mutate(|app| app.dismiss_chrome());
    apply_bookmark_operation(hwnd, &root, &item, operation);
}

unsafe fn apply_bookmark_operation(
    hwnd: HWND,
    root: &Path,
    item: &MenuBookmark,
    operation: BookmarkOperation,
) {
    match operation {
        BookmarkOperation::Open => mutate(|app| app.open_library_url(item.url.clone())),
        BookmarkOperation::Edit => {
            if let Some(id) = &item.id {
                manager::edit_bookmark(id.clone());
            }
        }
        BookmarkOperation::Delete => delete_bookmark(hwnd, root, item),
    }
}

pub(super) unsafe fn tray_menu(hwnd: HWND) {
    let Some(root) = snapshot() else {
        return;
    };
    let mut menu = vec![Item::command("显示 / 收起窗口", TRAY_SHOW)];
    let (lock_label, checked) = APP.with(|state| {
        let state = state.borrow();
        let app = state.as_ref().expect("main window");
        let lock = app
            .lock_key
            .map(|key| format!("锁定模式（鼠标穿透）    {}", key.label()))
            .unwrap_or_else(|| "锁定模式（鼠标穿透）".into());
        (
            lock,
            [
                app.locked,
                app.clean,
                app.preferences.animation,
                app.preferences.adblock.enabled,
            ],
        )
    });
    for ((action, label), checked) in [
        (LOCK, lock_label.as_str()),
        (CLEAN, "极简模式"),
        (ANIMATION, "启用动画"),
        (AD_BLOCK, "广告拦截"),
    ]
    .into_iter()
    .zip(checked)
    {
        menu.push(Item::command(label, action).with_check(checked));
    }
    let (favorites, bookmarks) = bookmark_entries(&root);
    menu.extend([
        Item::Separator,
        Item::command("设置", SETTINGS).with_mnemonic('S'),
        Item::Submenu {
            label: "收藏夹".into(),
            items: favorites,
        },
        Item::command("书签管理器", BOOKMARK_MANAGER),
        Item::command("历史记录", HISTORY),
        Item::command("自定义图标...", ICON_SETTINGS),
        Item::command("App 组管理", GROUP_MANAGER).with_mnemonic('G'),
    ]);
    let mut group_ids = Vec::new();
    let group_start = DYNAMIC + 4096;
    if let Ok(groups) = groups::handle(&root, "list", &Value::Null) {
        let mut items = Vec::new();
        for group in groups.as_array().into_iter().flatten() {
            if group.get("error").is_some_and(Value::is_string) {
                continue;
            }
            if let Some((id, name)) = group["id"].as_str().zip(group["name"].as_str()) {
                items.push(Item::command(name, group_start + group_ids.len()));
                group_ids.push(id.to_owned());
            }
        }
        if group_ids.is_empty() {
            items.push(Item::command("暂无 App 组", 0));
        }
        menu.push(Item::Submenu {
            label: "加载 App 组".into(),
            items,
        });
    }
    menu.extend([
        Item::command("恢复默认大小和位置", RESET_WINDOW).with_mnemonic('P'),
        Item::Separator,
        Item::command("创建桌面快捷方式", SHORTCUT).with_mnemonic('C'),
        Item::Separator,
        Item::command("增加实例", ADD_INSTANCE).with_mnemonic('N'),
        Item::command("重启实例", RESTART_INSTANCE).with_mnemonic('R'),
        Item::Separator,
        Item::command("关闭实例", EXIT).with_mnemonic('Q'),
    ]);
    tray_menu::open(hwnd, None, menu, move |command, operation| {
        if let Some(id) = command
            .checked_sub(group_start)
            .and_then(|index| group_ids.get(index))
        {
            manager::launch_from_tray(hwnd, root, id.clone());
        } else if let Some(item) = command
            .checked_sub(DYNAMIC)
            .and_then(|index| bookmarks.get(index))
        {
            apply_bookmark_operation(hwnd, &root, item, operation);
        } else {
            mutate(|app| app.action(command));
        }
    });
}

pub(super) unsafe fn begin_group_switch() -> bool {
    let mut started = false;
    mutate(|app| {
        if !app.group_switch {
            app.group_switch = true;
            for key in [app.boss_key, app.lock_key].into_iter().flatten() {
                unbind_hotkey(app.hwnd, key);
            }
            started = true;
        }
    });
    started
}

pub(super) unsafe fn end_group_switch(success: bool) {
    mutate(|app| {
        if !app.group_switch {
            return;
        }
        app.group_switch = false;
        if success {
            app.action(EXIT);
        } else {
            app.boss_key = app.boss_key.filter(|key| bind_hotkey(app.hwnd, *key));
            app.lock_key = app.lock_key.filter(|key| bind_hotkey(app.hwnd, *key));
            app.sync_preferences();
        }
    });
}

impl Hotkey {
    pub(super) fn label(self) -> String {
        let mut parts = Vec::new();
        for (modifier, name) in [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
            (MOD_WIN, "Win"),
        ] {
            if self.0 .0 & modifier.0 != 0 {
                parts.push(name.to_owned());
            }
        }
        let key = if (u32::from(VK_F1.0)..=u32::from(VK_F24.0)).contains(&self.1) {
            format!("F{}", self.1 - u32::from(VK_F1.0) + 1)
        } else {
            char::from_u32(self.1).unwrap_or_default().to_string()
        };
        parts.push(key);
        parts.join("+")
    }
}

impl App {
    pub(super) unsafe fn toggle_bookmarks(&mut self) {
        if !self.visible || self.locked {
            return;
        }
        if self.bookmark_sheet.is_some() {
            self.close_bookmarks();
            return;
        }
        let entries = match bookmarks::handle(&self.data_root, "list", &Value::Null) {
            Ok(entries) => entries,
            Err(error) => {
                show_error(
                    self.hwnd,
                    &Error::new(E_FAIL, format!("无法读取收藏夹：{error}")),
                );
                return;
            }
        };
        if !self.more_open {
            self.dismiss_chrome();
        } else {
            self.zoom_open = false;
            if self.opacity_preview.is_some() {
                self.commit_opacity_preview();
            }
        }
        self.bookmark_sheet = Some(entries);
        if self.opacity_preview.is_some() {
            self.cancel_opacity_preview();
        } else {
            self.layout();
        }
        self.chrome.focus("bookmarks-panel");
    }

    pub(super) unsafe fn close_bookmarks(&mut self) {
        self.bookmark_sheet = None;
        self.layout();
        self.focus_after_sheet();
    }

    pub(super) unsafe fn bookmark_current(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let (url, title) = tab.page_details();
        if !data::is_http_url(&url) {
            show_error(
                self.hwnd,
                &Error::new(E_INVALIDARG, "这里只能收藏 HTTP / HTTPS 网页"),
            );
            return;
        }
        let name = if title.trim().is_empty() {
            &url
        } else {
            &title
        };
        match bookmarks::handle(
            &self.data_root,
            "quick_add",
            &json!({"url":url,"name":name}),
        ) {
            Ok(_) => manager::bookmarks_changed(&self.data_root),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                corners::message_box(
                    Some(self.hwnd),
                    &HSTRING::from(error.to_string()),
                    w!("提示"),
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            Err(error) => show_error(self.hwnd, &Error::new(E_FAIL, error.to_string())),
        }
    }

    pub(super) fn group_entry(&self) -> Value {
        // A starting page uses the same portable placeholder as C# TrayChrome.
        let mut urls: Vec<_> = self.tabs.iter().map(Tab::group_url).collect();
        let url = if self.active < urls.len() {
            urls.remove(self.active)
        } else {
            HOME.to_owned()
        };
        let (left, top, width, height) =
            self.normal_bounds
                .map_or((None, None, 360, 640), |[left, top, right, bottom]| {
                    let dpi = unsafe { GetDpiForWindow(self.hwnd).max(96) } as i32;
                    (
                        Some(left * 96 / dpi),
                        Some(top * 96 / dpi),
                        (right - left) * 96 / dpi,
                        (bottom - top) * 96 / dpi,
                    )
                });
        json!({"name":"","url":url,"tabs":urls,"width":width,"height":height,"left":left,"top":top,
            "clean":self.clean,"icon":self.icon_path.as_ref(),"hotkey":self.boss_key.map(Hotkey::label).unwrap_or_default()})
    }

    pub(super) unsafe fn apply_group_icon(&mut self, icon: Option<&str>) -> std::io::Result<()> {
        let path = groups::local_icon(&self.data_root, &group_icon_path(icon));
        let icon = groups::load_icon(&path)?;
        self.replace_icon(path, icon);
        self.icon_override = true;
        Ok(())
    }

    pub(super) unsafe fn apply_group_entry(
        &mut self,
        entry: &Value,
        urls: Vec<String>,
    ) -> std::io::Result<()> {
        let icon_path =
            groups::local_icon(&self.data_root, &group_icon_path(entry["icon"].as_str()));
        let new_icon = (self.icon_path.as_ref() != Some(&icon_path))
            .then(|| groups::load_icon(&icon_path))
            .transpose()?;
        let desired = entry["hotkey"].as_str().and_then(Hotkey::parse);
        let previous = self.boss_key;
        if let Err(error) = self.apply_hotkeys(desired, self.lock_key) {
            if let Some(icon) = new_icon {
                let _ = DestroyIcon(icon);
            }
            return Err(error);
        }
        let current = self.group_entry();
        let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
        let size = |key, min, max, fallback| {
            entry[key]
                .as_f64()
                .unwrap_or(fallback)
                .round()
                .clamp(min, max) as i32
        };
        let width = size("width", f64::from(MIN_WIDTH), 3840.0, 360.0);
        let height = size("height", f64::from(MIN_HEIGHT), 2160.0, 640.0);
        let resize = if current["width"] != width || current["height"] != height {
            self.resize_window(None, (width * dpi / 96, height * dpi / 96))
        } else {
            Ok(())
        };
        if let Err(error) = resize {
            let _ = self.apply_hotkeys(previous, self.lock_key);
            if let Some(icon) = new_icon {
                let _ = DestroyIcon(icon);
            }
            return Err(std::io::Error::other(error));
        }
        self.boss_override = Some(desired);
        self.pending_hotkeys[0] = false;
        manager::hotkeys_changed(self);
        if let Some(icon) = new_icon {
            self.replace_icon(icon_path, icon);
            self.icon_override = true;
        }
        self.clean = entry["clean"].as_bool().unwrap_or(false);
        if self.clean {
            self.zoom_open = false;
            self.cancel_opacity_preview();
        }
        self.sync_mouse_hook();
        if current["url"] != urls[0] || current["tabs"] != json!(urls[1..]) {
            self.apply_tab_urls(urls);
        }
        self.layout();
        instances::schedule(self.hwnd);
        Ok(())
    }

    pub(super) fn startup_ready(&mut self) {
        if let Some(path) = &self.group_ready {
            if self.tabs.len() == self.startup_tabs
                && self.tabs.iter().all(|tab| tab.controller.is_some())
            {
                let _ = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(path);
                self.group_ready = None;
            }
        }
    }

    pub(super) fn startup_error(&self, error: &Error) {
        if let Some(path) = &self.group_ready {
            let _ = std::fs::write(path.with_extension("error"), error.to_string());
        }
    }
}

fn group_icon_path(icon: Option<&str>) -> PathBuf {
    PathBuf::from(
        icon.filter(|path| !path.is_empty())
            .unwrap_or(preferences::DEFAULT_ICON),
    )
}
