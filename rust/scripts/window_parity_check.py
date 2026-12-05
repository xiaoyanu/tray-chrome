"""Exercise native history and bookmark menus and settings shared by running instances."""

import argparse
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from desktop_check import (
    C, W, USER, Fixture, bounds, center, class_name, click, collect_windows, element,
    find_main, foreground, layer, lift, press, send_message, set_cursor, signature, stop,
    text, visible, wait_for, window_pid,
)
from library_check import ACTION, ask, click_label, devtools, eval_js, find_owned, panel

MAIN_CLASS = "TrayChromeRustPrototype"
get_menu_count = signature(USER, "GetMenuItemCount", C.c_int, W.HMENU)
get_menu_text = signature(USER, "GetMenuStringW", C.c_int, W.HMENU, W.UINT, W.LPWSTR, C.c_int, W.UINT)
get_menu_rect = signature(USER, "GetMenuItemRect", W.BOOL, W.HWND, W.HMENU, W.UINT, C.POINTER(W.RECT))
find_item = signature(USER, "GetDlgItem", W.HWND, W.HWND, C.c_int)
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


def right_click(point):
    assert set_cursor(*point), C.WinError(C.get_last_error())
    USER.mouse_event(0x0008, 0, 0, 0, 0)
    time.sleep(0.04)
    USER.mouse_event(0x0010, 0, 0, 0, 0)


def opacity_is(hwnd, percent):
    alpha = W.BYTE()
    return layer(hwnd, None, C.byref(alpha), None) and alpha.value == (percent * 255 + 50) // 100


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


def check(exe, only):
    fixture = Fixture()
    owned = []
    try:
        with tempfile.TemporaryDirectory(prefix="traychrome-window-parity-", ignore_cleanup_errors=True) as directory:
            temp = Path(directory)
            root = temp / "state"
            root.mkdir()
            base = fixture.url
            (root / "browser-settings.json").write_text(json.dumps({"mobile": False}), encoding="utf-8")
            (root / "session.json").write_text(json.dumps({"opacity": 73, "tabs": [base + "/first"]}), encoding="utf-8")

            def launch(*args):
                port = next_port()
                env = dict(os.environ, TRAYCHROME_STATE_DIR=str(root),
                           WEBVIEW2_USER_DATA_FOLDER=str(temp / f"profile-{port}"),
                           TRAYCHROME_DESKTOP_TEST_PORT=str(port))
                process = subprocess.Popen([str(exe), "--open", "--size", "640x540", "--position", "140,120", *args], cwd=exe.parent, env=env)
                owned.append(process)
                hwnd = wait_for(lambda: find_main(process.pid, MAIN_CLASS), "TrayChrome window")
                return process, hwnd, port

            def page(port, path):
                return next((target for target in devtools(port) if target["url"] == base + path), None)

            def navigate(port, current, path, title=None):
                target = wait_for(lambda: page(port, current), f"active {current}")
                eval_js(target, f"location.href = {json.dumps(base + path)}; true")
                target = wait_for(lambda: page(port, path), f"navigate to {path}")
                eval_js(target, f"document.title = {json.dumps(title or path)}")

            proc, hwnd, port = launch()
            wait_for(lambda: page(port, "/first"), "initial page")
            eval_js(page(port, "/first"), "document.title = '/first'")
            if only in ("all", "history"):
                navigate(port, "/first", "/second")
                navigate(port, "/second", "/first", "Same URL & new entry")
                navigate(port, "/first", "/third")
                lift(hwnd)
                foreground(hwnd)
                right_click(center(element(hwnd, "后退")))
                menu = wait_for(lambda: active_menu(proc.pid), "right-click Back opens native history", 4)
                assert labels(menu[1]) == ["Same URL && new entry", "/second", "/first"]
                click(item_point(menu, 2))
                wait_for(lambda: page(port, "/first"), "jump past a duplicate URL")
                right_click(center(element(hwnd, "前进")))
                menu = wait_for(lambda: active_menu(proc.pid), "right-click Forward opens native history", 4)
                assert labels(menu[1]) == ["/second", "Same URL && new entry", "/third"]
                click(item_point(menu, 2))
                wait_for(lambda: page(port, "/third"), "multi-step forward preserves history")
                right_click(center(element(hwnd, "前进")))
                time.sleep(0.25)
                assert not active_menu(proc.pid), "no forward menu at the end of history"
                send_message(hwnd, ACTION, 5, 0)  # new tab, with no back stack
                wait_for(lambda: len(devtools(port)) == 2, "new tab WebView")
                right_click(center(element(hwnd, "后退")))
                time.sleep(0.25)
                assert not active_menu(proc.pid), "history must be scoped to the current tab"
                send_message(hwnd, ACTION, 6, 0)
                print("Navigation: right-click menus, repeated URLs, multi-step jumps and tab isolation", flush=True)

            if only in ("all", "bookmarks"):
                send_message(hwnd, ACTION, 27, 0)
                bookmarks = wait_for(lambda: panel(port, "bookmarks"), "bookmark manager")
                check_config_button(bookmarks, root)
                saved = ask(bookmarks, "add", {"name": "First bookmark", "url": base + "/first"})
                mgr_hwnd = wait_for(lambda: find_owned(proc.pid, "书签管理器"), "bookmark manager window")
                send_message(mgr_hwnd, 0x0010, 0, 0)
                wait_for(lambda: not find_owned(proc.pid, "书签管理器"), "bookmark manager closed")
                lift(hwnd)
                foreground(hwnd)
                send_message(hwnd, ACTION, 24, 0)
                menu = wait_for(lambda: active_menu(proc.pid), "toolbar bookmarks menu", 4)
                right_click(item_point(menu, labels(menu[1]).index("First bookmark")))
                edit = wait_for(lambda: (m := active_menu(proc.pid)) and labels(m[1]) == ["编辑"] and m,
                                "bookmark right-click Edit", 4)
                click(item_point(edit, 0))
                bookmarks = wait_for(lambda: panel(port, "bookmarks"), "quick edit opens a fresh manager")
                wait_for(lambda: eval_js(bookmarks, "document.querySelector('#dialog').open"), "editor prefilled")
                eval_js(bookmarks, "document.querySelector('#edit input').value='Renamed bookmark'; saveEditor()")
                wait_for(lambda: not eval_js(bookmarks, "document.querySelector('#dialog').open"), "bookmark saved")
                assert ask(bookmarks, "list")[0]["id"] == saved["id"]
                assert ask(bookmarks, "list")[0]["name"] == "Renamed bookmark"

                def confirm_delete(answer):
                    lift(hwnd)
                    foreground(hwnd)
                    send_message(hwnd, ACTION, 24, 0)
                    menu = wait_for(lambda: active_menu(proc.pid), "reopen bookmarks menu")
                    click(item_point(menu, labels(menu[1]).index("Renamed bookmark")), middle=True)
                    dialog = wait_for(lambda: find_owned(proc.pid, "删除收藏夹"), "middle-click deletion confirmation", 4)
                    assert send_message(find_item(dialog, answer), 0xF5, 0, 0) == 0  # BM_CLICK
                    wait_for(lambda: not visible(dialog), "confirmation closes")

                confirm_delete(7)  # No
                assert len(ask(bookmarks, "list")) == 1
                confirm_delete(6)  # Yes
                wait_for(lambda: ask(bookmarks, "list") == [], "confirmed delete reaches disk")
                folder = ask(bookmarks, "add", {"name": "Folder"})
                ask(bookmarks, "add", {"name": "Inside", "url": base + "/inside", "parent": folder["id"]})
                click_label(bookmarks, "刷新")
                wait_for(lambda: eval_js(bookmarks, "!!document.querySelector('details')"), "refresh reads disk")
                eval_js(bookmarks, "document.querySelector('details summary').click()")
                click_label(bookmarks, "刷新")
                wait_for(lambda: eval_js(bookmarks, "document.querySelector('details[open] summary.selected')?.textContent === 'Folder'"),
                         "refresh preserves tree and selection")
                check_config_button(bookmarks, root)
                lift(hwnd)
                foreground(hwnd)
                assert set_cursor(*center(hwnd))
                assert post_message(hwnd, 0x8001, 0, 0x205)  # Invoke the tray icon's right-click callback.
                tray = wait_for(lambda: active_menu(proc.pid), "tray menu")
                assert set_cursor(*item_point(tray, labels(tray[1]).index("收藏夹")))
                submenu = wait_for(lambda: next((m for m in open_menus(proc.pid) if "Folder" in labels(m[1])), None), "tray bookmarks submenu")
                assert set_cursor(*item_point(submenu, labels(submenu[1]).index("Folder")))
                folder_menu = wait_for(lambda: next((m for m in open_menus(proc.pid) if "Inside" in labels(m[1])), None), "tray folder submenu")
                right_click(item_point(folder_menu, labels(folder_menu[1]).index("Inside")))
                wait_for(lambda: (m := active_menu(proc.pid)) and labels(m[1]) == ["编辑", "删除"], "tray folder bookmark context menu")
                press(0x1B)
                wait_for(lambda: not active_menu(proc.pid), "dismiss tray bookmark context")
                lift(hwnd)
                foreground(hwnd)
                send_message(hwnd, ACTION, 24, 0)
                menu = wait_for(lambda: active_menu(proc.pid), "open bookmarks again")
                assert set_cursor(*item_point(menu, labels(menu[1]).index("Folder")))
                folder_menu = wait_for(lambda: next((m for m in open_menus(proc.pid) if "Inside" in labels(m[1])), None), "toolbar folder submenu")
                click(item_point(folder_menu, labels(folder_menu[1]).index("Inside")))
                wait_for(lambda: page(port, "/inside") and not page(port, "/first"), "bookmark opens in the current tab")
                print("Bookmarks: edit by ID, confirm deletion, tray, refresh tree and open config", flush=True)

            if only in ("all", "settings"):
                peer, other, other_port = launch("--url", base + "/peer", "--instance-hotkey", "Ctrl+Alt+Shift+F10")
                wait_for(lambda: page(other_port, "/peer"), "peer WebView")
                peer_page = page(other_port, "/peer")
                send_message(hwnd, ACTION, 26, 0)
                send_message(other, ACTION, 26, 0)
                settings = wait_for(lambda: panel(port, "scripts"), "first settings window")
                peer_settings = wait_for(lambda: panel(other_port, "scripts"), "peer settings window")
                assert opacity_is(hwnd, 73) and opacity_is(other, 73), "legacy opacity loads in both instances"
                ask(settings, "appearance_save", {"opacity": 52})
                wait_for(lambda: opacity_is(hwnd, 52) and opacity_is(other, 52), "saved opacity reaches a running peer", 4)
                original = ask(peer_settings, "hotkeys_get")
                # Windows allows only one window to own each global key. An occupied key should not be saved.
                assert register_hotkey(None, 1, 0x0007, 0x7A), "reserve Ctrl+Alt+Shift+F11"
                try:
                    before = ask(settings, "hotkeys_get")
                    try:
                        ask(settings, "hotkeys_save", {"boss": "Ctrl+Alt+Shift+F11"})
                    except AssertionError as error:
                        assert "快捷键已被占用" in str(error)
                    else:
                        raise AssertionError("local save accepted an occupied hotkey")
                    assert ask(settings, "hotkeys_get") == before
                finally:
                    unregister_hotkey(None, 1)
                ask(settings, "hotkeys_save", {"boss": "Ctrl+Alt+Shift+F7", "lock": "Ctrl+Alt+Shift+F8", "pause": False})
                received = wait_for(lambda: (keys := ask(peer_settings, "hotkeys_get"))
                                    and keys["lock"] == "Ctrl+Alt+Shift+F8" and keys["pause"] is False and keys,
                                    "settings reach the already-open second process", 6)
                assert received["actualBoss"] == "Ctrl+Alt+Shift+F10"
                assert received["actualLock"] == original["actualLock"], "keep lock binding when the new key is occupied"
                click_label(peer_settings, "快捷键")
                wait_for(lambda: eval_js(peer_settings, "$('lock-hotkey').value === 'Ctrl+Alt+Shift+F8' && !$('hotkey-media').checked"),
                         "peer settings form reflects the shared hotkeys")
                eval_js(peer_page, "document.querySelector('audio').play(); true")
                wait_for(lambda: eval_js(peer_page, "!document.querySelector('audio').paused"), "peer page plays audio")
                foreground(other)
                press(0x11, 0x12, 0x10, 0x79)  # Peer override remains F10.
                wait_for(lambda: not visible(other), "peer boss key hides its window")
                assert not eval_js(peer_page, "document.querySelector('audio').paused"), "media setting leaves playback running"
                press(0x11, 0x12, 0x10, 0x79)
                wait_for(lambda: visible(other), "peer boss key restores its window")
                ask(settings, "hotkeys_save", {"lock": "Ctrl+Alt+Shift+F9"})
                wait_for(lambda: ask(peer_settings, "hotkeys_get")["lock"] == "Ctrl+Alt+Shift+F9", "peer is waiting for new lock key")
                ask(settings, "hotkeys_save", {"lock": ""})
                wait_for(lambda: ask(peer_settings, "hotkeys_get")["actualLock"] == "未绑定", "lock disable reaches peer", 6)
                send_message(hwnd, ACTION, 4, 0)
                slider = wait_for(lambda: next((c for c in collect_windows(hwnd) if visible(c) and text(c, class_name) == "msctls_trackbar32"), None), "opacity slider")
                send_message(slider, 0x405, 1, 34)  # TBM_SETPOS
                send_message(hwnd, 0x114, 5, slider)  # WM_HSCROLL / TB_THUMBTRACK
                assert opacity_is(hwnd, 34) and opacity_is(other, 52), "drag previews locally"
                ask(peer_settings, "appearance_save", {"opacity": 45})
                wait_for(lambda: ask(settings, "appearance_get")["opacity"] == 45,
                         "peer save reaches the instance with an active preview", 4)
                assert opacity_is(hwnd, 34) and opacity_is(other, 45), "peer save preserves local drag preview"
                send_message(hwnd, 0x114, 8, slider)  # TB_ENDTRACK
                wait_for(lambda: opacity_is(other, 34), "completed slide reaches peer", 4)
                send_message(slider, 0x405, 1, 0)
                send_message(hwnd, 0x114, 5, slider)
                assert not visible(hwnd) and opacity_is(other, 34)
                send_message(hwnd, ACTION, 30, 0)  # Show instance
                assert visible(hwnd) and opacity_is(hwnd, 34)
                ask(settings, "hotkeys_save", {"boss": "Ctrl+Alt+Shift+F6", "lock": "Ctrl+Alt+Shift+F9"})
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
    parser.add_argument("--only", choices=("all", "history", "bookmarks", "settings"), default="all")
    args = parser.parse_args()
    check(args.exe.resolve(strict=True), args.only)
