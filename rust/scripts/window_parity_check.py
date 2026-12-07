"""Exercise native history and bookmark menus and settings shared by running instances."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from desktop_check import (
    C, W, USER, Fixture, bounds, center, class_name, click, collect_windows,
    find_main, foreground, get_cursor, layer, lift, native_text, press, rgb, send_message, set_cursor, signature, stop,
    set_text, text, visible, wait_for, window_pid,
)
from library_check import (
    ACTION, ChromeUI, ask, cdp, checked, click_label, current_rows, devtools, eval_js,
    fill_control, find_owned, panel, select_icon_file, set_checked,
)
from parity_check import check_shortcut_icon, png_image

MAIN_CLASS = "TrayChromeRustPrototype"
get_menu_count = signature(USER, "GetMenuItemCount", C.c_int, W.HMENU)
get_menu_text = signature(USER, "GetMenuStringW", C.c_int, W.HMENU, W.UINT, W.LPWSTR, C.c_int, W.UINT)
get_menu_rect = signature(USER, "GetMenuItemRect", W.BOOL, W.HWND, W.HMENU, W.UINT, C.POINTER(W.RECT))
get_menu_state = signature(USER, "GetMenuState", W.UINT, W.HMENU, W.UINT, W.UINT)
find_item = signature(USER, "GetDlgItem", W.HWND, W.HWND, C.c_int)
get_foreground = signature(USER, "GetForegroundWindow", W.HWND)
window_from_point = signature(USER, "WindowFromPoint", W.HWND, W.POINT)
post_message = signature(USER, "PostMessageW", W.BOOL, W.HWND, W.UINT, W.WPARAM, W.LPARAM)
register_hotkey = signature(USER, "RegisterHotKey", W.BOOL, W.HWND, C.c_int, W.UINT, W.UINT)
unregister_hotkey = signature(USER, "UnregisterHotKey", W.BOOL, W.HWND, C.c_int)


def next_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def open_menus(pid):
    for hwnd in collect_windows():
        owner = W.DWORD()
        window_pid(hwnd, C.byref(owner))
        if owner.value == pid and visible(hwnd) and text(hwnd, class_name) == "#32768":
            menu = send_message(hwnd, 0x1E1, 0, 0)  # MN_GETHMENU
            if menu:
                yield hwnd, menu


def active_menu(pid):
    return next(open_menus(pid), None)


def labels(menu):
    result = []
    for index in range(get_menu_count(menu)):
        label = C.create_unicode_buffer(512)
        get_menu_text(menu, index, label, len(label), 0x0400)  # MF_BYPOSITION
        result.append(label.value)
    return result


def item_point(menu, index):
    hwnd, handle = menu
    rect = W.RECT()
    assert get_menu_rect(None, handle, index, C.byref(rect)), (bounds(hwnd), index)
    return (rect.left + rect.right) // 2, (rect.top + rect.bottom) // 2


def item_highlighted(menu, index):
    state = get_menu_state(menu[1], index, 0x0400)  # MF_BYPOSITION
    return visible(menu[0]) and state != 0xffffffff and state & 0x0080  # MF_HILITE


def highlight_item(menu, index):
    x, y = item_point(menu, index)
    cursor = W.POINT()
    assert get_cursor(C.byref(cursor)), C.WinError(C.get_last_error())
    if (cursor.x, cursor.y) == (x, y):
        x -= 2
    assert set_cursor(x, y), C.WinError(C.get_last_error())
    wait_for(lambda: item_highlighted(menu, index), "highlight the menu item", 4)
    return x, y


def right_click(point):
    assert set_cursor(*point), C.WinError(C.get_last_error())
    USER.mouse_event(0x0008, 0, 0, 0, 0)
    time.sleep(0.04)
    USER.mouse_event(0x0010, 0, 0, 0, 0)


def activate(hwnd):
    lift(hwnd)
    foreground(hwnd)
    if get_foreground() != hwnd:
        lift(hwnd, -1)
        send_message(hwnd, ACTION, 30, 0)  # Show and focus through TrayChrome.
    if get_foreground() != hwnd:
        left, _, right, bottom = bounds(hwnd)
        click(((left + right) // 2, bottom - 27))
    wait_for(lambda: get_foreground() == hwnd, "activate TrayChrome window", 4)


def dismiss_dialog(dialog, answer=None):
    def button():
        if answer is not None:
            return find_item(dialog, answer)
        return next((child for child in collect_windows(dialog) if text(child, class_name) == "Button"), None)

    send_message(wait_for(button, "confirmation button", 4), 0xF5, 0, 0)  # BM_CLICK
    wait_for(lambda: not visible(dialog), "confirmation closes", 4)


def opacity_is(hwnd, percent):
    alpha = W.BYTE()
    return layer(hwnd, None, C.byref(alpha), None) and alpha.value == (percent * 255 + 50) // 100


def check_menu_theme(menu, dark):
    _, y = item_point(menu, 0)
    sample = rgb((bounds(menu[0])[0] + 8, y))
    assert (max(sample) < 105 if dark else min(sample) > 160), sample


def check_tray_and_more(pid, hwnd, port, base):
    send_message(hwnd, ACTION, 27, 0)
    manager = wait_for(lambda: panel(port, "bookmarks"), "bookmark manager for tray menu")
    folder = ask(manager, "add", {"name": "Theme & folder"})
    ask(manager, "add", {"parent": folder["id"], "name": "Tray & bookmark", "url": base + "/menu"})
    send_message(wait_for(lambda: find_owned(pid, "书签管理器"), "bookmarks window"), 0x0010, 0, 0)
    ui = ChromeUI(port, hwnd)

    def open_tray():
        activate(hwnd)
        assert set_cursor(*ui.point("#more"))
        post_message(hwnd, 0x8001, 0, 0x0205)  # Tray callback / WM_RBUTTONUP
        return wait_for(lambda: active_menu(pid), "tray menu")

    def close_menu():
        press(0x1B)
        wait_for(lambda: not active_menu(pid), "menu closes")

    def submenu(menu, label, first_item):
        highlight_item(menu, labels(menu[1]).index(label))
        return wait_for(lambda: next((m for m in open_menus(pid) if first_item in labels(m[1])), None),
                        f"{label} opens")

    for dark in (False, True):
        if dark:
            send_message(hwnd, ACTION, 40, 0)
        menu = open_tray()
        check_menu_theme(menu, dark)
        group_menu = submenu(menu, "加载 App 组", "暂无 App 组")
        check_menu_theme(group_menu, dark)
        press(0x1B)
        close_menu()
        activate(hwnd)
        ui.click("#more")
        wait_for(lambda: ui.shown("#menu"), "more menu")
        assert ui.eval("document.querySelector('[data-action=theme]').getAttribute('aria-pressed')") == str(dark).lower()
        ui.more("proxy")
        check_menu_theme(wait_for(lambda: active_menu(pid), "proxy menu"), dark)
        close_menu()

    open_tray()
    press(0x53)  # S, Settings mnemonic
    settings = wait_for(lambda: panel(port, "scripts"), "dark tray mnemonic opens Settings")
    send_message(wait_for(lambda: find_owned(pid, "设置"), "settings window"), 0x0010, 0, 0)

    def bookmark_submenu():
        tray = open_tray()
        bookmarks = submenu(tray, "收藏夹", "Theme && folder")
        return submenu(bookmarks, "Theme && folder", "Tray && bookmark")

    menu = bookmark_submenu()
    right_click(highlight_item(menu, 0))
    context = wait_for(lambda: (m := active_menu(pid)) and labels(m[1]) == ["编辑", "删除"] and m,
                       "nested tray bookmark right-click")
    check_menu_theme(context, True)
    close_menu()
    menu = bookmark_submenu()
    click(highlight_item(menu, 0), middle=True)
    dialog = wait_for(lambda: find_owned(pid, "删除收藏夹"), "nested tray bookmark middle-click")
    dismiss_dialog(dialog, 6)
    send_message(hwnd, ACTION, 27, 0)
    manager = wait_for(lambda: panel(port, "bookmarks"), "bookmark manager reopened")
    assert ask(manager, "list")[0]["children"] == []
    print("Menus: tray and App groups, more and both proxy entries, check mark, mnemonic and tray bookmark gestures",
          flush=True)


def check_config_button(bookmarks, root):
    config = root / "Bookmarks.chrome.json"
    before = config.read_bytes() if config.exists() else None
    windows = set(collect_windows())
    launched = None
    try:
        click_label(bookmarks, "打开配置文件")
        launched = wait_for(lambda: next((w for w in collect_windows() if w not in windows and visible(w)
                             and config.name in text(w)), None), "bookmarks config opens in the editor", 6)
        if before is None:
            assert json.loads(config.read_text(encoding="utf-8"))["roots"]["bookmark_bar"]["children"] == []
        else:
            assert config.read_bytes() == before, "opening the configuration must not rewrite it"
    finally:
        if launched:
            send_message(launched, 0x0010, 0, 0)  # WM_CLOSE, only the newly opened editor window


def check_drafts(settings, root, proc, hwnd, port):
    click_label(settings, "外观设置")
    wait_for(lambda: checked(settings, "#toolbar-bookmarks"), "appearance controls loaded")
    set_checked(settings, "#dark-theme", True)
    fill_control(settings, "#corner-radius", "17")
    click_label(settings, "浏览器设置")
    wait_for(lambda: eval_js(settings, "document.getElementById('default-zoom')?.value"), "browser controls loaded")
    fill_control(settings, "#default-zoom", "125")
    click_label(settings, "外观设置")
    wait_for(lambda: checked(settings, "#dark-theme") and eval_js(settings, "document.getElementById('corner-radius')?.value") == "17",
             "appearance draft survives a tab switch", 3)
    click_label(settings, "快捷键")
    wait_for(lambda: eval_js(settings, "document.getElementById('boss-hotkey')?.value"), "hotkey controls loaded")
    assert register_hotkey(None, 3, 0x0007, 0x7A), "reserve Ctrl+Alt+Shift+F11"
    try:
        fill_control(settings, "#boss-hotkey", "Ctrl+Alt+Shift+F11")
        click_label(settings, "应用")
        wait_for(lambda: eval_js(settings, "document.getElementById('settings-status')?.textContent.includes('快捷键已被占用')"),
                 "batch apply reports a conflicting shortcut")
        stored = json.loads((root / "browser-settings.json").read_text(encoding="utf-8"))
        assert not stored.get("dark_theme") and stored.get("default_zoom", 0.8) == 0.8, stored
    finally:
        unregister_hotkey(None, 3)
    click_label(settings, "应用")
    wait_for(lambda: ask(settings, "appearance_get")["dark"] and ask(settings, "browser_get")["zoom"] == "125",
             "one apply saves drafts from multiple tabs")
    assert ask(settings, "hotkeys_get")["actualBoss"] == "Ctrl+Alt+Shift+F11"
    click_label(settings, "外观设置")
    fill_control(settings, "#corner-radius", "21")
    click_label(settings, "保存并关闭")
    wait_for(lambda: not find_owned(proc.pid, "设置"), "save and close dismisses settings")
    send_message(hwnd, ACTION, 26, 0)
    settings = wait_for(lambda: panel(port, "scripts"), "settings reopened")
    click_label(settings, "外观设置")
    wait_for(lambda: eval_js(settings, "document.getElementById('corner-radius')?.value === '21'"), "reopen reads the saved change")
    fill_control(settings, "#corner-radius", "22")
    click_label(settings, "关闭")
    wait_for(lambda: not find_owned(proc.pid, "设置"), "close dismisses settings")
    stored = json.loads((root / "browser-settings.json").read_text(encoding="utf-8"))
    assert stored["radius"] == 21, "Close discards unsaved edits"
    print("Settings drafts: keep edits across tabs, reject a conflicting batch, apply, save and close, and discard", flush=True)


def check(exe, only):
    fixture = Fixture()
    owned = []
    try:
        with tempfile.TemporaryDirectory(prefix="traychrome-window-parity-", ignore_cleanup_errors=True) as directory:
            temp = Path(directory)
            root = temp / "state"
            root.mkdir()
            base = fixture.url
            prefs = {"mobile": False}
            if only == "panels":
                prefs.update(opacity=100, bottom_toolbar=["zoom", "opacity"])
            if only == "menus":
                prefs.update(opacity=100, bottom_toolbar=["proxy"])
            if only == "visibility":
                prefs.update(opacity=60)
            (root / "browser-settings.json").write_text(json.dumps(prefs), encoding="utf-8")
            (root / "session.json").write_text(json.dumps({"opacity": 73, "tabs": [base + "/first"]}), encoding="utf-8")

            def launch(*args, shown=True):
                port = next_port()
                env = dict(os.environ, TRAYCHROME_STATE_DIR=str(root),
                           WEBVIEW2_USER_DATA_FOLDER=str(temp / f"profile-{port}"),
                           TRAYCHROME_DESKTOP_TEST_PORT=str(port))
                process = subprocess.Popen([str(exe), "--open", "--size", "640x540", "--position", "140,120", *args], cwd=exe.parent, env=env)
                owned.append(process)
                hwnd = wait_for(lambda: find_main(process.pid, MAIN_CLASS, shown=shown), "TrayChrome window")
                return process, hwnd, port

            def page(port, path):
                return next((target for target in devtools(port) if target["url"] == base + path), None)

            def navigate(port, current, path, title=None):
                target = wait_for(lambda: page(port, current), f"active {current}")
                eval_js(target, f"location.href = {json.dumps(base + path)}; true")
                target = wait_for(lambda: page(port, path), f"navigate to {path}")
                eval_js(target, f"document.title = {json.dumps(title or path)}")

            boss = ("--instance-hotkey", "Ctrl+Alt+Shift+F9") if only == "visibility" else ()
            proc, hwnd, port = launch(*boss)
            wait_for(lambda: page(port, "/first"), "initial page")
            eval_js(page(port, "/first"), "document.title = '/first'")
            ui = ChromeUI(port, hwnd)
            if only == "menus":
                check_tray_and_more(proc.pid, hwnd, port, base)

            if only == "visibility":
                # Observe the native hide before the main thread has finished its WebView2 updates.
                def restore(message, wparam, lparam):
                    deadline = time.monotonic() + 3
                    while visible(hwnd):
                        assert time.monotonic() < deadline, "0% did not hide the window"
                        time.sleep(0.001)
                    send_message(hwnd, message, wparam, lparam)

                commands = (
                    (ACTION, 30, 0),  # Show instance
                    (0x0312, 0x1778, 0),  # WM_HOTKEY, Ctrl+Alt+Shift+F9
                    (0x8001, 1, 0x0202),  # Tray left-button release
                )
                with ThreadPoolExecutor(max_workers=1) as input_thread:
                    for attempt in range(12):
                        send_message(hwnd, ACTION, 4, 0)
                        wait_for(lambda: ui.shown("#opacity-slider"), "opacity slider opens")
                        pending = input_thread.submit(restore, *commands[attempt % len(commands)])
                        ui.eval("document.getElementById('opacity-slider').dispatchEvent(new KeyboardEvent('keydown', {key:'Home', bubbles:true}))")
                        pending.result(timeout=5)
                        wait_for(lambda: visible(hwnd) and opacity_is(hwnd, 60),
                                 f"restore saved opacity after 0% (attempt {attempt + 1})", 3)
                print("Visibility: 12 immediate restores via instance action, boss key, and tray callback", flush=True)

            if only == "history-write":
                history = root / "history.json"
                wait_for(history.is_file, "first visit is written")
                history.unlink()
                history.mkdir()  # A directory is unwritable as a history file.
                navigate(port, "/first", "/history-failure")
                wait_for(lambda: fixture.seen("loaded", "history-failure"), "navigation completes with history unavailable")
                log, = (root / "logs").glob(f"TrayChrome-*-{proc.pid}.log")
                wait_for(lambda: "Recording visit history failed" in log.read_text(encoding="utf-8"),
                         "the write failure reaches the diagnostic log", 6)
                assert "tray notification accepted: true" in log.read_text(encoding="utf-8"), "Explorer accepted the alert"
                history.rmdir()
                navigate(port, "/history-failure", "/history-recovery")
                wait_for(lambda: history.is_file() and base + "/history-recovery" in history.read_text(encoding="utf-8"),
                         "history writer recovers without restart")
                print("History: forced disk error logged, alert accepted by Explorer, and later writes succeed", flush=True)

            if only == "panels":
                target = page(port, "/first")
                wait_for(lambda: fixture.seen("loaded", "first"), "page has settled")
                activate(hwnd)
                def viewport():
                    return eval_js(target, "[window.innerWidth, window.innerHeight]")

                def check_overlay(selector, above):
                    popup = wait_for(lambda: ui.rect(selector), "quick control is visible")
                    point = ui.point(selector)
                    container = next(child for child in collect_windows(hwnd) if text(child, class_name) == "WRY_WEBVIEW")
                    hit = window_from_point(W.POINT(*point))
                    assert hit == container or (hit and hit in collect_windows(container)), "quick control must be above the WebView"
                    nav = ui.rect("#navigation")
                    assert popup[3] <= nav[1] if above else popup[1] >= nav[3]

                before = viewport()
                for action, selector in (("zoom", "#zoom-input"), ("opacity", "#opacity-slider")):
                    ui.more(action)
                    check_overlay(selector, above=True)
                    assert viewport() == before, f"{action} keeps the viewport"
                    press(0x1B)
                    wait_for(lambda: not ui.shown(selector), "Escape dismisses quick control")
                ui.more("opacity")
                wait_for(lambda: ui.shown("#opacity-slider"), "opacity reopened")
                x, y, _, _ = bounds(hwnd)
                click((x + 25, y + 145))
                wait_for(lambda: not ui.shown("#opacity-slider"), "clicking the WebView dismisses opacity")
                ui.more("address_position")
                wait_for(lambda: ui.eval("!!document.querySelector('[data-dock=top]')"), "toolbar at top")
                before = viewport()
                for action, selector in (("zoom", "#zoom-input"), ("opacity", "#opacity-slider")):
                    ui.more(action)
                    check_overlay(selector, above=False)
                    assert viewport() == before, f"{action} keeps the viewport from the top"
                    press(0x1B)
                    wait_for(lambda: not ui.shown(selector), f"{action} closes")
                print("Quick controls: bottom and top placement, actual pointer hit testing, dismissal, and unchanged viewport", flush=True)

            if only == "reopen":
                send_message(hwnd, ACTION, 5, 0)
                wait_for(lambda: ui.value("#address") == "", "new tab selected")
                ui.navigate(base + "/reopen")
                wait_for(lambda: fixture.seen("loaded", "reopen"), "tab is navigated before closing")
                send_message(hwnd, ACTION, 6, 0)
                wait_for(lambda: not page(port, "/reopen"), "initial tab closes")
                failure = root / "fail-tab-initialization"
                failure.write_text("fail\n" + base + "/reopen", encoding="utf-8")
                activate(hwnd)
                press(0x11, 0x10, 0x54)  # Ctrl+Shift+T
                def initialization_error():
                    foreground_window = get_foreground()
                    if text(foreground_window, class_name) == "#32770":
                        if any("Desktop test: tab initialization failed" in native_text(child)
                               for child in collect_windows(foreground_window)):
                            return foreground_window
                    return None

                dialog = wait_for(initialization_error, "both initialization attempts fail")
                dismiss_dialog(dialog)
                assert not page(port, "/reopen"), "failed controller is disposed"
                failure.write_text("retry\n" + base + "/reopen", encoding="utf-8")
                post_message(hwnd, ACTION, 15, 0)
                post_message(hwnd, ACTION, 15, 0)
                wait_for(lambda: fixture.seen("loaded", "reopen", 2),
                         "the same closed tab is available after failure and recovers after retry")
                assert len([view for view in devtools(port) if view["url"] != "http://tauri.localhost/"]) == 2, "repeat during initialization opens one tab"
                send_message(hwnd, ACTION, 15, 0)
                time.sleep(0.25)
                assert len([view for view in devtools(port) if view["url"] != "http://tauri.localhost/"]) == 2, "successful restoration consumes the record"
                print("Reopen: controller retry, final failure, repeated key and successful restoration", flush=True)

            if only in ("all", "history"):
                navigate(port, "/first", "/second")
                navigate(port, "/second", "/first", "Same URL & new entry")
                navigate(port, "/first", "/third")
                activate(hwnd)
                right_click(ui.point("#back"))
                menu = wait_for(lambda: active_menu(proc.pid), "right-click Back opens native history", 4)
                assert labels(menu[1]) == ["Same URL && new entry", "/second", "/first"]
                click(highlight_item(menu, 2))
                wait_for(lambda: page(port, "/first"), "jump past a duplicate URL")
                right_click(ui.point("#forward"))
                menu = wait_for(lambda: active_menu(proc.pid), "right-click Forward opens native history", 4)
                assert labels(menu[1]) == ["/second", "Same URL && new entry", "/third"]
                click(highlight_item(menu, 2))
                wait_for(lambda: page(port, "/third"), "multi-step forward preserves history")
                right_click(ui.point("#forward"))
                time.sleep(0.25)
                assert not active_menu(proc.pid), "no forward menu at the end of history"
                send_message(hwnd, ACTION, 5, 0)  # new tab, with no back stack
                wait_for(lambda: len([view for view in devtools(port) if view["url"] != "http://tauri.localhost/"]) == 2, "new tab WebView")
                right_click(ui.point("#back"))
                time.sleep(0.25)
                assert not active_menu(proc.pid), "history must be scoped to the current tab"
                send_message(hwnd, ACTION, 6, 0)
                print("Navigation: right-click menus, repeated URLs, multi-step jumps and tab isolation", flush=True)

            if only == "tabs":
                long_title = "Complete tab title & " + "long title text " * 5 + "end"
                send_message(hwnd, ACTION, 5, 0)
                wait_for(lambda: len([view for view in devtools(port) if view["url"] != "http://tauri.localhost/"]) == 2, "second tab opened")
                eval_js(page(port, "/first"), f"document.title = {json.dumps(long_title)}")
                selector = ".tab:has(.tab-title)"
                wait_for(lambda: ui.eval(f"[...document.querySelectorAll({json.dumps(selector)})].some(e => e.title === {json.dumps(long_title + chr(10) + base + '/first')})"),
                         "updated tab title includes the full URL")
                tab_id = ui.eval(f"[...document.querySelectorAll('.tab')].find(tab => tab.querySelector('.tab-title').textContent === {json.dumps(long_title)}).dataset.tab")
                activate(hwnd)
                send_message(hwnd, ACTION, 40, 0)
                right_click(ui.point(f'[data-tab="{tab_id}"] .tab-select'))
                tab_menu = wait_for(lambda: active_menu(proc.pid), "native tab right-click menu")
                _, y = item_point(tab_menu, 0)
                assert max(rgb((bounds(tab_menu[0])[0] + 8, y))) < 105
                press(0x1B)
                wait_for(lambda: not active_menu(proc.pid), "dark tab menu closes")
                send_message(hwnd, ACTION, 40, 0)
                send_message(hwnd, ACTION, 6, 0)
                print("Tabs: title tooltip contains untruncated title and URL, with a dark native context menu", flush=True)

            if only in ("all", "bookmarks"):
                send_message(hwnd, ACTION, 27, 0)
                bookmarks = wait_for(lambda: panel(port, "bookmarks"), "bookmark manager")
                check_config_button(bookmarks, root)
                saved = ask(bookmarks, "add", {"name": "First bookmark", "url": base + "/first"})
                mgr_hwnd = wait_for(lambda: find_owned(proc.pid, "书签管理器"), "bookmark manager window")
                send_message(mgr_hwnd, 0x0010, 0, 0)
                wait_for(lambda: not find_owned(proc.pid, "书签管理器"), "bookmark manager closed")
                activate(hwnd)
                send_message(hwnd, ACTION, 24, 0)
                menu = wait_for(lambda: active_menu(proc.pid), "toolbar bookmarks menu", 4)
                right_click(highlight_item(menu, labels(menu[1]).index("First bookmark")))
                edit = wait_for(lambda: (m := active_menu(proc.pid)) and labels(m[1]) == ["编辑"] and m,
                                "bookmark right-click Edit", 4)
                click(highlight_item(edit, 0))
                bookmarks = wait_for(lambda: panel(port, "bookmarks"), "quick edit opens a fresh manager")
                wait_for(lambda: eval_js(bookmarks, "document.querySelector('[role=dialog]')?.checkVisibility()"), "editor prefilled")
                fill_control(bookmarks, "#bookmark-name", "Renamed bookmark")
                click_label(bookmarks, "保存")
                wait_for(lambda: not eval_js(bookmarks, "document.querySelector('[role=dialog]')?.checkVisibility()"), "bookmark saved")
                assert ask(bookmarks, "list")[0]["id"] == saved["id"]
                assert ask(bookmarks, "list")[0]["name"] == "Renamed bookmark"

                def confirm_delete(answer):
                    activate(hwnd)
                    send_message(hwnd, ACTION, 24, 0)
                    menu = wait_for(lambda: active_menu(proc.pid), "reopen bookmarks menu")
                    click(highlight_item(menu, labels(menu[1]).index("Renamed bookmark")), middle=True)
                    dialog = wait_for(lambda: find_owned(proc.pid, "删除收藏夹"), "middle-click deletion confirmation", 4)
                    dismiss_dialog(dialog, answer)

                confirm_delete(7)  # No
                assert len(ask(bookmarks, "list")) == 1
                confirm_delete(6)  # Yes
                wait_for(lambda: ask(bookmarks, "list") == [], "confirmed delete reaches disk")
                folder = ask(bookmarks, "add", {"name": "Folder"})
                ask(bookmarks, "add", {"name": "Inside", "url": base + "/inside", "parent": folder["id"]})
                click_label(bookmarks, "刷新")
                wait_for(lambda: eval_js(bookmarks, "!!document.querySelector('#rows [aria-expanded=false]')"), "refresh reads disk")
                eval_js(bookmarks, "document.querySelector('#rows [aria-expanded=false]').click()")
                click_label(bookmarks, "刷新")
                wait_for(lambda: eval_js(bookmarks, "document.querySelector('#rows [data-selected=true] [aria-expanded=true]')?.textContent === 'Folder'"),
                         "refresh preserves tree and selection")
                check_config_button(bookmarks, root)
                activate(hwnd)
                assert set_cursor(*center(hwnd))
                assert post_message(hwnd, 0x8001, 0, 0x205)  # Invoke the tray icon's right-click callback.
                tray = wait_for(lambda: active_menu(proc.pid), "tray menu")
                highlight_item(tray, labels(tray[1]).index("收藏夹"))
                submenu = wait_for(lambda: next((m for m in open_menus(proc.pid) if "Folder" in labels(m[1])), None), "tray bookmarks submenu")
                highlight_item(submenu, labels(submenu[1]).index("Folder"))
                folder_menu = wait_for(lambda: next((m for m in open_menus(proc.pid) if "Inside" in labels(m[1])), None), "tray folder submenu")
                right_click(highlight_item(folder_menu, labels(folder_menu[1]).index("Inside")))
                wait_for(lambda: (m := active_menu(proc.pid)) and labels(m[1]) == ["编辑", "删除"], "tray folder bookmark context menu")
                press(0x1B)
                wait_for(lambda: not active_menu(proc.pid), "dismiss tray bookmark context")
                activate(hwnd)
                send_message(hwnd, ACTION, 24, 0)
                menu = wait_for(lambda: active_menu(proc.pid), "open bookmarks again")
                highlight_item(menu, labels(menu[1]).index("Folder"))
                folder_menu = wait_for(lambda: next((m for m in open_menus(proc.pid) if "Inside" in labels(m[1])), None), "toolbar folder submenu")
                click(highlight_item(folder_menu, labels(folder_menu[1]).index("Inside")))
                wait_for(lambda: page(port, "/inside") and not page(port, "/first"), "bookmark opens in the current tab")
                navigate(port, "/inside", "/quick-bookmark", "Quick bookmark fixture")
                send_message(hwnd, ACTION, 29, 0)
                wait_for(lambda: "Quick bookmark fixture" in eval_js(bookmarks, "document.getElementById('rows').innerText"),
                         "quick bookmark refreshes an already-open manager", 5)
                assert post_message(hwnd, ACTION, 29, 0)
                duplicate = wait_for(lambda: find_owned(proc.pid, "提示"), "duplicate bookmark prompt", 4)
                dismiss_dialog(duplicate)
                saved = json.loads((root / "Bookmarks.chrome.json").read_text(encoding="utf-8"))
                children = saved["roots"]["bookmark_bar"]["children"]
                assert sum(item.get("url") == base + "/quick-bookmark" for item in children) == 1
                activate(hwnd)
                send_message(hwnd, ACTION, 24, 0)
                light = wait_for(lambda: active_menu(proc.pid), "light bookmark menu")
                x, y = item_point(light, 0)
                light_background = rgb((bounds(light[0])[0] + 8, y))
                press(0x1B)
                wait_for(lambda: not active_menu(proc.pid), "light menu closes")
                send_message(hwnd, ACTION, 40, 0)  # Dark theme
                send_message(hwnd, ACTION, 24, 0)
                dark = wait_for(lambda: active_menu(proc.pid), "dark bookmark menu")
                x, y = item_point(dark, 0)
                dark_background = rgb((bounds(dark[0])[0] + 8, y))
                assert max(dark_background) < 105 and min(light_background) > 150, (light_background, dark_background)
                highlight_item(dark, labels(dark[1]).index("Folder"))
                dark_folder = wait_for(lambda: next((m for m in open_menus(proc.pid) if "Inside" in labels(m[1])), None),
                                       "nested dark menu")
                previous_loads = len(fixture.events.get("/signal/loaded/inside", []))
                right_click(highlight_item(dark_folder, 0))
                click(highlight_item(dark_folder, 0))
                wait_for(lambda: fixture.seen("loaded", "inside", previous_loads + 1), "mouse opens a nested dark bookmark")
                activate(hwnd)
                ui.more("bookmarks")
                dark = wait_for(lambda: active_menu(proc.pid), "dark menu reopens for keyboard selection")
                for index, label in enumerate(labels(dark[1])):
                    if label:
                        press(0x28)  # Down skips the separator.
                        wait_for(lambda: item_highlighted(dark, index), f"keyboard selects {label}", 4)
                press(0x0D)
                wait_for(lambda: page(port, "/quick-bookmark"), "keyboard opens a dark bookmark")
                send_message(hwnd, ACTION, 40, 0)
                print("Bookmarks: edit and delete, cross-window refresh, duplicate prevention and both menu themes", flush=True)

            if only in ("all", "groups"):
                send_message(hwnd, ACTION, 28, 0)
                groups = wait_for(lambda: panel(port, "groups"), "App group manager")
                manager = wait_for(lambda: find_owned(proc.pid, "App 组管理"), "App group window")
                wait_for(lambda: eval_js(groups, f"!!document.querySelector('[data-key=\"{proc.pid}\"]')"), "local instance")
                wait_for(lambda: eval_js(groups, "!!document.querySelector('#rows img')"), "App row has an icon preview")
                peer, other, other_port = launch("--hidden", "--url", base + "/group-peer",
                                                "--instance-hotkey", "Ctrl+Alt+Shift+F12", shown=False)
                wait_for(lambda: page(other_port, "/group-peer"), "hidden peer loaded")
                wait_for(lambda: any(row["pid"] == peer.pid for row in current_rows(root)), "peer snapshot")
                activate(hwnd)
                send_message(hwnd, ACTION, 28, 0)  # Reactivate the existing group manager.
                wait_for(lambda: eval_js(groups, f"!!document.querySelector('[data-key=\"{peer.pid}\"]')"),
                         "live view refreshes on activation")
                eval_js(groups, f"document.querySelector('[data-key=\"{peer.pid}\"]').dispatchEvent(new MouseEvent('dblclick', {{bubbles:true}}))")
                dialog_open = lambda: eval_js(groups, "document.querySelector('[role=dialog]')?.checkVisibility()")
                wait_for(dialog_open, "remote editor")
                urls = [base + "/group-updated", base + "/group-extra-tab"]
                fill_control(groups, "#group-entry-urls", "\n".join(urls))
                assert register_hotkey(None, 3, 0x0007, 0x7A), "reserve Ctrl+Alt+Shift+F11"
                try:
                    fill_control(groups, "#group-entry-hotkey", "Ctrl+Alt+Shift+F11")
                    click_label(groups, "应用")
                    wait_for(lambda: eval_js(groups, "document.getElementById('dialog-error')?.textContent.includes('快捷键已被占用')"),
                             "remote conflict stays in the originating dialog", 5)
                    assert dialog_open() and not find_owned(peer.pid, "错误")
                    assert page(other_port, "/group-peer"), "conflicting edit keeps the original tab"
                finally:
                    unregister_hotkey(None, 3)
                click_label(groups, "应用")
                wait_for(lambda: not dialog_open(), "remote retry acknowledged")
                wait_for(lambda: page(other_port, "/group-updated") and page(other_port, "/group-extra-tab"),
                         "remote instance loads both updated tabs")

                def edit_peer_tabs(targets):
                    eval_js(groups, f"document.querySelector('[data-key=\"{peer.pid}\"]').dispatchEvent(new MouseEvent('dblclick', {{bubbles:true}}))")
                    wait_for(dialog_open, "remote tab editor")
                    fill_control(groups, "#group-entry-urls", "\n".join(targets))
                    click_label(groups, "应用")
                    wait_for(lambda: not dialog_open(), "tab edit acknowledged")

                original = page(other_port, "/group-updated")
                other_tab = page(other_port, "/group-extra-tab")
                eval_js(original, "document.body.appendChild(document.createElement('textarea')).value = '未提交的内容'")
                load_count = len(fixture.events.get("/signal/loaded/group-updated", []))
                edit_peer_tabs([urls[0], base + "/group-changed", base + "/group-added"])
                wait_for(lambda: page(other_port, "/group-changed") and page(other_port, "/group-added"),
                         "the second tab navigates and the third opens")
                kept = page(other_port, "/group-updated")
                assert kept["id"] == original["id"], "editing another tab must preserve the unchanged WebView"
                assert eval_js(kept, "document.querySelector('textarea').value") == "未提交的内容"
                assert page(other_port, "/group-changed")["id"] == other_tab["id"]
                assert len(fixture.events.get("/signal/loaded/group-updated", [])) == load_count
                send_message(other, ACTION, 12, 0)  # Select the second tab before editing.
                urls = [base + "/group-changed", urls[0]]
                wait_for(lambda: any(row["pid"] == peer.pid and row["entry"]["url"] == urls[0] for row in current_rows(root)),
                         "the second tab is active")
                edit_peer_tabs(urls)
                wait_for(lambda: not page(other_port, "/group-added"), "extra tab closes")
                assert page(other_port, "/group-updated")["id"] == original["id"]
                assert page(other_port, "/group-changed")["id"] == other_tab["id"]

                icon = temp / "group-icon.png"
                icon.write_bytes(png_image())
                row = f"document.querySelector('#rows [data-key=\"{peer.pid}\"]')"
                eval_js(groups, f"{row}.dispatchEvent(new MouseEvent('contextmenu',{{bubbles:true}}))")
                click_label(groups, "更换图标…")
                select_icon_file(proc.pid, icon)
                wait_for(lambda: eval_js(groups, f"{row}?.querySelector('img')?.src.startsWith('data:image/png;')"
                                                f" && {row}.querySelector('img').naturalWidth === 20"),
                         "separate icon action updates the preview")
                assert page(other_port, "/group-updated") and page(other_port, "/group-changed"), "icon edit keeps tabs"
                group = ask(groups, "create", {"name": "Overwrite fixture"})["id"]
                click_label(groups, "刷新")
                wait_for(lambda: eval_js(groups, f"document.querySelector('select').querySelector('[value=\"{group}\"]') != null"), "fixture group listed")
                fill_control(groups, "#app-group", group)
                wait_for(lambda: "组内没有 App" in eval_js(groups, "document.getElementById('rows').innerText"), "empty group selected")
                group_path = root / "app-groups" / group
                before = group_path.read_bytes()
                click_label(groups, "把所有已开 App 保存成组")
                snapshot_path = root / "instances" / f"{peer.pid}.json"
                with snapshot_path.open("rb"):
                    click_label(groups, "覆盖")
                    wait_for(lambda: eval_js(groups, "document.getElementById('dialog-error')?.textContent.includes('的完整配置')"),
                             "overwrite reports an unwritable peer snapshot")
                    assert group_path.read_bytes() == before, "failed capture preserves the selected group"
                click_label(groups, "覆盖")
                wait_for(lambda: len(ask(groups, "get", {"id": group})) == 2, "overwrite captures hidden instance")
                saved = next(row for row in ask(groups, "get", {"id": group}) if row["url"] == urls[0])
                assert saved["tabs"] == urls[1:]
                saved_icon = Path(saved["icon"])
                assert saved_icon.parent == root / "custom-icons" and saved_icon.read_bytes() == icon.read_bytes()
                wait_for(lambda: not dialog_open(), "overwrite editor closes")
                shortcut = Path(ask(groups, "shortcut", {"id": group}))
                try:
                    check_shortcut_icon(shortcut, exe, "--launch-app-group")
                finally:
                    shortcut.unlink(missing_ok=True)
                exported = temp / "另存的配置.json"
                click_label(groups, "更多")
                click_label(groups, "另存组文件…")
                dialog = wait_for(lambda: find_owned(proc.pid, "另存 App 组"), "save-group file picker")
                editor = wait_for(
                    lambda: next((c for c in collect_windows(dialog)
                                  if visible(c) and text(c, class_name) == "Edit"
                                  and native_text(c).lower() in ("apps", "apps.json")), None),
                    "group file name editor",
                )
                set_text(editor, str(exported))
                dismiss_dialog(dialog, 1)
                wait_for(exported.is_file, "group file saved at the chosen location")
                assert json.loads(exported.read_bytes()) == json.loads(group_path.read_bytes())
                send_message(manager, 0x0010, 0, 0)
                wait_for(lambda: not find_owned(proc.pid, "App 组管理"), "group manager closes")
                send_message(hwnd, ACTION, 28, 0)
                groups = wait_for(lambda: panel(port, "groups"), "group manager reopens")
                wait_for(lambda: eval_js(groups, "document.querySelector('select').value") == group,
                         "last group selection restored")
                send_message(other, ACTION, 3, 0)
                peer.wait(timeout=8)
                print("App groups: activation, remote tab edits and icon picking, failed and successful hidden-instance overwrite", flush=True)

            if only in ("all", "drafts"):
                send_message(hwnd, ACTION, 26, 0)
                settings = wait_for(lambda: panel(port, "scripts"), "settings window")
                check_drafts(settings, root, proc, hwnd, port)

            if only in ("all", "settings"):
                peer, other, other_port = launch("--url", base + "/peer", "--instance-hotkey", "Ctrl+Alt+Shift+F10")
                wait_for(lambda: page(other_port, "/peer"), "peer WebView")
                peer_page = page(other_port, "/peer")
                send_message(hwnd, ACTION, 26, 0)
                send_message(other, ACTION, 26, 0)
                settings = wait_for(lambda: panel(port, "scripts"), "first settings window")
                peer_settings = wait_for(lambda: panel(other_port, "scripts"), "peer settings window")
                assert opacity_is(hwnd, 73) and opacity_is(other, 73), "legacy opacity loads in both instances"
                ask(settings, "settings_save", {"appearance": {"opacity": 52}})
                wait_for(lambda: opacity_is(hwnd, 52) and opacity_is(other, 52), "saved opacity reaches a running peer", 4)
                original = ask(peer_settings, "hotkeys_get")
                # Windows allows only one window to own each global key. An occupied key should not be saved.
                assert register_hotkey(None, 1, 0x0007, 0x7A), "reserve Ctrl+Alt+Shift+F11"
                try:
                    before = ask(settings, "hotkeys_get")
                    try:
                        ask(settings, "settings_save", {"hotkeys": {"boss": "Ctrl+Alt+Shift+F11"}})
                    except AssertionError as error:
                        assert "快捷键已被占用" in str(error)
                    else:
                        raise AssertionError("local save accepted an occupied hotkey")
                    assert ask(settings, "hotkeys_get") == before
                finally:
                    unregister_hotkey(None, 1)
                ask(settings, "settings_save", {"hotkeys": {
                    "boss": "Ctrl+Alt+Shift+F7", "lock": "Ctrl+Alt+Shift+F8", "pause": False,
                }})
                received = wait_for(lambda: (keys := ask(peer_settings, "hotkeys_get"))
                                    and keys["lock"] == "Ctrl+Alt+Shift+F8" and keys["pause"] is False and keys,
                                    "settings reach the already-open second process", 6)
                assert received["actualBoss"] == "Ctrl+Alt+Shift+F10"
                assert received["actualLock"] == original["actualLock"], "keep lock binding when the new key is occupied"
                click_label(peer_settings, "快捷键")
                wait_for(lambda: eval_js(peer_settings, "document.getElementById('lock-hotkey')?.value === 'Ctrl+Alt+Shift+F8'")
                         and not checked(peer_settings, "#hotkey-media"),
                         "peer settings form reflects the shared hotkeys")
                eval_js(peer_page, "document.querySelector('audio').play(); true")
                wait_for(lambda: eval_js(peer_page, "!document.querySelector('audio').paused"), "peer page plays audio")
                foreground(other)
                press(0x11, 0x12, 0x10, 0x79)  # Peer override remains F10.
                wait_for(lambda: not visible(other), "peer boss key hides its window")
                assert not eval_js(peer_page, "document.querySelector('audio').paused"), "media setting leaves playback running"
                press(0x11, 0x12, 0x10, 0x79)
                wait_for(lambda: visible(other), "peer boss key restores its window")
                ask(settings, "settings_save", {"hotkeys": {"lock": "Ctrl+Alt+Shift+F9"}})
                wait_for(lambda: ask(peer_settings, "hotkeys_get")["lock"] == "Ctrl+Alt+Shift+F9", "peer is waiting for new lock key")
                ask(settings, "settings_save", {"hotkeys": {"lock": ""}})
                wait_for(lambda: ask(peer_settings, "hotkeys_get")["actualLock"] == "未绑定", "lock disable reaches peer", 6)
                send_message(hwnd, ACTION, 4, 0)
                wait_for(lambda: ui.shown("#opacity-slider"), "opacity slider")
                x, y = ui.eval("""(() => {
                    const r = document.querySelector('#opacity-control [data-slot=slider-track]').getBoundingClientRect();
                    return [r.left + r.width * 0.34, r.top + r.height / 2];
                })()""")
                cdp(ui.target, "Input.dispatchMouseEvent", {"type": "mousePressed", "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1})
                wait_for(lambda: opacity_is(hwnd, 34) and opacity_is(other, 52), "drag previews locally")
                ask(peer_settings, "settings_save", {"appearance": {"opacity": 45}})
                wait_for(lambda: ask(settings, "appearance_get")["opacity"] == 45,
                         "peer save reaches the instance with an active preview", 4)
                assert opacity_is(hwnd, 34) and opacity_is(other, 45), "peer save preserves local drag preview"
                cdp(ui.target, "Input.dispatchMouseEvent", {"type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1})
                wait_for(lambda: opacity_is(other, 34), "completed slide reaches peer", 4)
                ui.eval("document.getElementById('opacity-slider').dispatchEvent(new KeyboardEvent('keydown', {key:'Home', bubbles:true}))")
                wait_for(lambda: not visible(hwnd) and opacity_is(other, 34), "zero hides this instance")
                send_message(hwnd, ACTION, 30, 0)  # Show instance
                wait_for(lambda: visible(hwnd) and opacity_is(hwnd, 34), "show restores the shared opacity")
                ask(settings, "settings_save", {"hotkeys": {
                    "boss": "Ctrl+Alt+Shift+F6", "lock": "Ctrl+Alt+Shift+F9",
                }})
                wait_for(lambda: ask(peer_settings, "hotkeys_get")["lock"] == "Ctrl+Alt+Shift+F9", "peer receives occupied lock key")
                send_message(hwnd, ACTION, 3, 0)
                proc.wait(timeout=8)
                wait_for(lambda: ask(peer_settings, "hotkeys_get")["actualLock"] == "Ctrl+Alt+Shift+F9",
                         "peer registers the updated lock when it becomes free", 6)
                send_message(other, ACTION, 3, 0)
                peer.wait(timeout=8)
                _, reopened, _ = launch()
                assert opacity_is(reopened, 34), "latest shared opacity survives instance exit and restart"
                print("Settings: two running instances, legacy opacity, conflicts, overrides and 0% restore", flush=True)
    finally:
        for process in owned:
            stop(process)
        fixture.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    sections = ("tabs", "reopen", "panels", "menus", "history", "history-write", "bookmarks", "groups", "drafts", "settings", "visibility")
    parser.add_argument("--only", choices=("all", *sections), default="all")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    for section in sections if args.only == "all" else (args.only,):
        check(exe, section)
