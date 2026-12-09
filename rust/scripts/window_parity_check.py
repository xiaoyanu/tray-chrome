"""Exercise browser controls, tray menus and settings shared by running instances."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import tkinter as tk
from urllib.parse import urlsplit

from desktop_check import (
    C, GDI, W, USER, Fixture, ancestor, bounds, center, class_name, click, collect_windows, drag,
    find_main, foreground, layer, lift, move_pointer, native_text, press, rgb, send_message, set_cursor, signature, stop,
    set_text, text, visible, wait_for, window_order, window_pid,
)
from library_check import (
    ACTION, ChromeUI, ask, cdp, checked, click_label, current_rows, devtools, eval_js,
    fill_control, find_owned, panel, select_icon_file, select_option, set_checked,
)
from parity_check import check_shortcut_icon, png_image

MAIN_CLASS = "TrayChromeRustPrototype"
find_item = signature(USER, "GetDlgItem", W.HWND, W.HWND, C.c_int)
get_foreground = signature(USER, "GetForegroundWindow", W.HWND)
window_from_point = signature(USER, "WindowFromPoint", W.HWND, W.POINT)
post_message = signature(USER, "PostMessageW", W.BOOL, W.HWND, W.UINT, W.WPARAM, W.LPARAM)
register_hotkey = signature(USER, "RegisterHotKey", W.BOOL, W.HWND, C.c_int, W.UINT, W.UINT)
unregister_hotkey = signature(USER, "UnregisterHotKey", W.BOOL, W.HWND, C.c_int)
get_dpi = signature(USER, "GetDpiForWindow", W.UINT, W.HWND)
get_region = signature(USER, "GetWindowRgn", C.c_int, W.HWND, W.HRGN)
round_region = signature(GDI, "CreateRoundRectRgn", W.HRGN, *([C.c_int] * 6))
equal_region = signature(GDI, "EqualRgn", W.BOOL, W.HRGN, W.HRGN)
delete_region = signature(GDI, "DeleteObject", W.BOOL, W.HRGN)
is_zoomed = signature(USER, "IsZoomed", W.BOOL, W.HWND)
is_iconic = signature(USER, "IsIconic", W.BOOL, W.HWND)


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


def right_click(point):
    move_pointer(point)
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
        click(center(hwnd))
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


def open_tray(pid, hwnd, ui):
    activate(hwnd)
    assert set_cursor(*ui.point("#more"))
    assert post_message(hwnd, 0x8001, 0, 0x0205)  # Tray callback / WM_RBUTTONUP
    tray = wait_for(lambda: find_owned(pid, "TrayChrome 托盘菜单"), "HTML tray menu")
    wait_for(lambda: get_foreground() == tray, "tray menu gets its native foreground window")
    port = urlsplit(ui.target["webSocketDebuggerUrl"]).port
    target = wait_for(lambda: tray_target(port), "tray WebView")
    wait_for(lambda: eval_js(target, "document.hasFocus() && !!document.querySelector('[role=menu]')"),
             "tray menu gets WebView keyboard focus")
    return tray


def tray_target(port):
    return next((target for target in devtools(port) if target["url"] == "http://tauri.localhost/tray.html"), None)


def hover_tray(point):
    x, y = point
    move_pointer((x - 2, y))
    time.sleep(0.025)
    move_pointer(point)


def tray_item_point(target, hwnd, name, label):
    item = json.dumps([name, label])
    rect = wait_for(lambda: eval_js(target, f"""(() => {{
        const [name, label] = {item};
        const menu = document.querySelector('[role=menu][aria-label="' + name + '"]');
        const row = [...(menu?.querySelectorAll('[role^=menuitem]') ?? [])]
            .find(item => item.innerText.trim().startsWith(label));
        if (!row?.checkVisibility()) return null;
        const r = row.getBoundingClientRect();
        return [(r.left + r.right) * devicePixelRatio / 2, (r.top + r.bottom) * devicePixelRatio / 2];
    }})()"""), f"{label} in {name}")
    left, top, _, _ = bounds(hwnd)
    return left + round(rect[0]), top + round(rect[1])


def click_tray_item(target, tray, name, label):
    point = tray_item_point(target, tray, name, label)
    hover_tray(point)
    wait_for(lambda: eval_js(target, f"""
        document.querySelector('[role=menuitem][data-highlighted]')?.textContent === {json.dumps(label)} &&
          getComputedStyle(document.querySelector('.tray-menu')).opacity === "1"
    """), f"highlight {label} in the fully shown {name}")
    USER.mouse_event(0x0002, 0, 0, 0, 0)
    time.sleep(0.04)
    USER.mouse_event(0x0004, 0, 0, 0, 0)


def check_tray_theme(target, name, dark):
    select = json.dumps(f'[role=menu][aria-label="{name}"]')
    expected = "rgb(34, 41, 54)" if dark else "rgb(255, 255, 255)"
    wait_for(lambda: eval_js(target, f"""(() => {{
        const menu = document.querySelector({select});
        return menu && getComputedStyle(menu).backgroundColor;
    }})()""") == expected, f"{name} uses selected theme", 5)

def menu_labels(target, name):
    selector = json.dumps(f'[role=menu][aria-label="{name}"] [role=menuitem] .tray-menu-label')
    return eval_js(target, f"""
        document.hasFocus() && document.documentElement.dataset.trayPhase === "shown"
            ? [...document.querySelectorAll({selector})].map(item => item.textContent)
            : []
    """)


def check_tray_animation(pid, hwnd, ui, port):
    tray = open_tray(pid, hwnd, ui)
    target = wait_for(lambda: tray_target(port), "tray animation page")
    wait_for(lambda: eval_js(target, "getComputedStyle(document.querySelector('.tray-menu')).animationName") == "tray-enter",
             "tray CSS enter animation")
    eval_js(target, '''(() => {
        window.trayEnters = 0;
        window.trayExits = 0;
        document.addEventListener("animationstart", event => {
            if (!event.target.matches('.tray-menu[data-slot="dropdown-menu-content"]')) return;
            if (event.animationName === "tray-enter") window.trayEnters++;
            if (event.animationName === "tray-exit") window.trayExits++;
        });
    })()''')
    press(0x1B)
    wait_for(lambda: not visible(tray), "tray closes after animation")
    assert eval_js(target, "window.trayExits") == 1
    for index in range(10):
        assert open_tray(pid, hwnd, ui) == tray, "reuse the tray host"
        wait_for(lambda: eval_js(target, "window.trayEnters") == index + 1, "each open animates")
        press(0x1B)
        wait_for(lambda: not visible(tray), "tray hides after animation")
    assert eval_js(target, "window.trayExits") == 11
    assert open_tray(pid, hwnd, ui) == tray
    x, y = eval_js(target, """(() => {
        const {left, top, bottom} = document.querySelector('.tray-menu').getBoundingClientRect();
        return [(left - 9) * devicePixelRatio, (top + bottom) / 2 * devicePixelRatio];
    })()""")
    left, top, _, _ = bounds(tray)
    shadow = (left + round(x), top + round(y))
    move_pointer(shadow)
    wait_for(lambda: ancestor(window_from_point(W.POINT(*shadow)), 2) != tray,
             "the native shadow pixels pass through")
    press(0x1B)
    wait_for(lambda: not visible(tray), "Escape closes with the cursor in the shadow")
    assert open_tray(pid, hwnd, ui) == tray
    click(shadow)
    wait_for(lambda: not visible(tray), "clicking through the shadow dismisses the menu")
    print("Tray animation: 10 successive opens and closes on one native host, with shadow click-through", flush=True)


def check_animation_preference(pid, hwnd, ui, port):
    tray = open_tray(pid, hwnd, ui)
    target = wait_for(lambda: tray_target(port), "animation preference tray")
    click(tray_item_point(target, tray, "托盘菜单", "启用动画"))
    wait_for(lambda: not visible(tray), "animation checkbox closes")
    open_tray(pid, hwnd, ui)
    assert eval_js(target, "getComputedStyle(document.querySelector('.tray-menu')).animationName") == "none"
    exits = eval_js(target, "window.trayExits")
    press(0x1B)
    wait_for(lambda: not visible(tray), "tray also closes with animation off")
    assert eval_js(target, "window.trayExits") == exits

    activate(hwnd)
    assert ui.activate("#more")
    wait_for(lambda: ui.shown("#menu"), "More opens with animation off")
    for name in ("opacity", "zoom", "bookmarks"):
        assert ui.activate(f"#menu [data-action='{name}']")
        wait_for(lambda: ui.shown(f"#{name}-panel"), f"{name} opens")
        assert ui.eval("document.querySelector('#sheet').hasAttribute('data-animate')") is False
        assert ui.activate(f"#{name}-panel [data-dismiss]")
        wait_for(lambda: ui.shown("#menu"), f"{name} returns with animation off")
    assert ui.activate("#menu [data-action=proxy]")
    wait_for(lambda: eval_js(target, "!!document.querySelector('[aria-label=代理]')"), "proxy with animation off")
    assert eval_js(target, "getComputedStyle(document.querySelector('.tray-menu')).animationName") == "none"
    press(0x1B)
    wait_for(lambda: not visible(tray), "proxy closes with animation off")

    open_tray(pid, hwnd, ui)
    click(tray_item_point(target, tray, "托盘菜单", "设置"))
    settings = wait_for(lambda: panel(port, "scripts"), "settings for animation preference")
    settings_hwnd = wait_for(lambda: find_owned(pid, "设置"), "settings window")
    assert signature(USER, "GetWindow", W.HWND, W.HWND, W.UINT)(settings_hwnd, 4) == hwnd, "settings is owned by the browser"
    ask(settings, "settings_save", {"window": {"animation": True}})
    send_message(settings_hwnd, 0x0010, 0, 0)
    open_tray(pid, hwnd, ui)
    wait_for(lambda: eval_js(target, "getComputedStyle(document.querySelector('.tray-menu')).animationName") == "tray-enter",
             "settings re-enables tray animation without restarting")
    press(0x1B)
    wait_for(lambda: not visible(tray), "animated tray closes again")
    print("Animation preference: tray checkbox, More panels and proxy, re-enable from Settings", flush=True)


def tray_radius_is(target, label, radius):
    selector = json.dumps(f'[role=menu][aria-label="{label}"]')
    return eval_js(target, f"""(() => {{
        const menu = document.querySelector({selector});
        return menu && getComputedStyle(menu).borderTopLeftRadius;
    }})()""") == f"{radius}px"


def native_radius_is(hwnd, radius):
    actual = round_region(0, 0, 1, 1, 0, 0)
    try:
        kind = get_region(hwnd, actual)
        if not radius:
            return kind == 2
        if kind != 3:
            return False
        left, top, right, bottom = bounds(hwnd)
        width, height = right - left, bottom - top
        diameter = (radius * get_dpi(hwnd) + 48) // 96 * 2
        diameter = min(diameter, width, height)
        expected = round_region(0, 0, width + 1, height + 1, diameter, diameter)
        try:
            return equal_region(actual, expected)
        finally:
            delete_region(expected)
    finally:
        delete_region(actual)


def manager_radius_is(target, radius):
    return eval_js(target, """(() => {
        const frame = document.querySelector('#manager-frame');
        return frame && getComputedStyle(frame).borderTopLeftRadius;
    })()""") == f"{radius}px"


def check_frame_transparency(target, hwnd):
    assert eval_js(target, """[document.documentElement, document.body, document.getElementById('root')]
        .every(node => getComputedStyle(node).backgroundColor === 'rgba(0, 0, 0, 0)')""")
    offset_x, offset_y = eval_js(target, """(() => {
        const r = document.getElementById('manager-frame').getBoundingClientRect();
        return [r.left * devicePixelRatio, r.top * devicePixelRatio];
    })()""")
    left, top, right, bottom = bounds(hwnd)
    corner = (left + round(offset_x) + 1, top + round(offset_y) + 1)
    inside = (left + round(offset_x) + 60, top + round(offset_y) + 12)
    blue = (28, 100, 185)
    backdrop = tk.Tk()
    try:
        backdrop.overrideredirect(True)
        backdrop.configure(bg="#1c64b9")
        backdrop.geometry(f"{right-left}x{bottom-top}+{left}+{top}")
        backdrop.update()
        lift(ancestor(backdrop.winfo_id(), 2), -1)
        wait_for(lambda: rgb(corner) == blue, "solid backdrop for the window corner", pump=backdrop.update)
        lift(hwnd, -1)
        foreground(hwnd)
        wait_for(lambda: rgb(inside) != blue, "settings renders on top of the backdrop", pump=backdrop.update)
        sample = rgb(corner)
        assert all(channel * .6 <= value <= channel + 2 for value, channel in zip(sample, blue)), sample
    finally:
        lift(hwnd, -2)
        backdrop.destroy()


def check_corners(pid, hwnd, port):
    send_message(hwnd, ACTION, 26, 0)
    settings = wait_for(lambda: panel(port, "scripts"), "settings for rounding")
    settings_hwnd = wait_for(lambda: find_owned(pid, "设置"), "settings frame")
    click_label(settings, "外观设置")
    send_message(hwnd, ACTION, 27, 0)
    bookmarks = wait_for(lambda: panel(port, "bookmarks"), "bookmarks frame")
    ui = ChromeUI(port, hwnd)
    shell_radius = "getComputedStyle(document.querySelector('#window-content')).borderTopLeftRadius"

    def check_surfaces(radius, change_to=None):
        wait_for(lambda: ui.eval(shell_radius) == f"{radius}px", f"browser frame uses {radius}px", 5)
        for label, target in (("Settings", settings), ("Bookmarks", bookmarks)):
            wait_for(lambda: manager_radius_is(target, radius), f"{label} frame uses {radius}px", 5)
        tray = open_tray(pid, hwnd, ui)
        target = wait_for(lambda: tray_target(port), "HTML tray menu page")
        wait_for(lambda: tray_radius_is(target, "托盘菜单", radius), f"tray menu uses {radius}px", 5)
        hover_tray(tray_item_point(target, tray, "托盘菜单", "加载 App 组"))
        wait_for(lambda: tray_radius_is(target, "加载 App 组", radius), f"tray submenu uses {radius}px", 5)
        if change_to is not None:
            ask(settings, "settings_save", {"appearance": {"radius": change_to}})
            for name in ("托盘菜单", "加载 App 组"):
                wait_for(lambda: tray_radius_is(target, name, change_to), f"open {name} uses {change_to}px", 5)
        click(ui.point("#address"))
        wait_for(lambda: not visible(tray), "outside click closes tray and submenu")

    check_surfaces(8, change_to=12)
    fill_control(settings, "#corner-radius", "20")
    click_label(settings, "应用")
    check_surfaces(20)
    set_checked(settings, "#rounded-corners", False)
    click_label(settings, "应用")
    check_surfaces(0)
    set_checked(settings, "#rounded-corners", True)
    click_label(settings, "应用")
    check_surfaces(20)
    check_frame_transparency(settings, settings_hwnd)

    # Native dialogs and new window sizes must use the saved appearance too.
    send_message(hwnd, ACTION, 29, 0)
    assert post_message(hwnd, ACTION, 29, 0)
    dialog = wait_for(lambda: find_owned(pid, "提示"), "duplicate bookmark message")
    wait_for(lambda: native_radius_is(dialog, 20), "native message uses 20px", 5)
    dismiss_dialog(dialog)
    left, top, right, bottom = bounds(settings_hwnd)
    assert window_order(settings_hwnd, None, 0, 0, right - left - 70, bottom - top - 50, 0x16)
    assert manager_radius_is(settings, 20)
    for label, zoomed, radius in (("最大化窗口", True, 0), ("还原窗口", False, 20)):
        eval_js(settings, f"document.querySelector('button[aria-label={label}]').click()")
        wait_for(lambda: bool(is_zoomed(settings_hwnd)) == zoomed and manager_radius_is(settings, radius),
                 f"Settings {label} and frame radius", 5)

    def frame_point(selector):
        left, top, _, _ = bounds(settings_hwnd)
        x, y = eval_js(settings, f"""(() => {{
            const r = document.querySelector({json.dumps(selector)}).getBoundingClientRect();
            return [(r.left + r.right) * devicePixelRatio / 2, (r.top + r.bottom) * devicePixelRatio / 2];
        }})()""")
        return left + round(x), top + round(y)

    activate(settings_hwnd)
    original = bounds(settings_hwnd)
    title = frame_point("#manager-frame [data-tauri-drag-region]")
    drag(title, (title[0] + 32, title[1] + 24))
    moved = wait_for(lambda: bounds(settings_hwnd) if bounds(settings_hwnd)[:2] != original[:2] else None,
                     "drag HTML title bar")
    edge = frame_point('#manager-frame [data-resize="East"]')
    drag(edge, (edge[0] + 40, edge[1]))
    wait_for(lambda: bounds(settings_hwnd)[2] > moved[2], "resize from HTML frame edge")
    click(frame_point('button[aria-label="最小化窗口"]'))
    wait_for(lambda: is_iconic(settings_hwnd), "minimize from HTML title bar")
    send_message(hwnd, ACTION, 26, 0)
    wait_for(lambda: not is_iconic(settings_hwnd) and manager_radius_is(settings, 20),
             "restored Settings keeps its rounded frame")

    ask(settings, "settings_save", {"appearance": {"radius": 200}})
    send_message(hwnd, ACTION, 28, 0)
    groups = wait_for(lambda: panel(port, "groups"), "App group manager with large radius")
    group_hwnd = wait_for(lambda: find_owned(pid, "App 组管理"), "App group frame")
    dpi = get_dpi(group_hwnd)
    assert window_order(group_hwnd, None, 0, 0, 392 * dpi // 96, 382 * dpi // 96, 0x16)
    click_label(groups, "添加 App")
    wait_for(lambda: eval_js(groups, """(() => {
        const save = document.querySelector('#edit button[type=submit]');
        if (!save) return false;
        const r = save.getBoundingClientRect();
        return save.contains(document.elementFromPoint((r.left + r.right) / 2, (r.top + r.bottom) / 2));
    })()"""), "200px frame does not clip the editor submit button")
    click_label(groups, "取消")
    ask(settings, "settings_save", {"appearance": {"radius": 20}})
    print("Corners: live 8px, 20px, disabled and restored across browser, managers, dialogs and tray submenus",
          flush=True)


def check_tray_and_more(pid, hwnd, port, base):
    send_message(hwnd, ACTION, 27, 0)
    manager = wait_for(lambda: panel(port, "bookmarks"), "bookmark manager for tray menu")
    folder = ask(manager, "add", {"name": "Theme & folder"})
    ask(manager, "add", {"parent": folder["id"], "name": "Tray & bookmark", "url": base + "/menu"})
    send_message(wait_for(lambda: find_owned(pid, "书签管理器"), "bookmarks window"), 0x0010, 0, 0)
    ui = ChromeUI(port, hwnd)

    tray = open_tray(pid, hwnd, ui)
    target = wait_for(lambda: tray_target(port), "tray page")
    wait_for(lambda: eval_js(target, "document.hasFocus()"), "tray page receives focus")
    requests = eval_js(target, """(async () => {
        const requests = [];
        const ipc = window.__TAURI_INTERNALS__.convertFileSrc('tray_menu_request', 'ipc');
        const fetch = window.fetch;
        const outside = document.body.appendChild(document.createElement('button'));
        window.fetch = (url, options) => {
            if (url === ipc) {
                const {type} = JSON.parse(options.body).request;
                if (type !== 'layout') requests.push(type);
                // A right press on the tray icon makes the native host ignore dismissal.
                if (type === 'dismiss') {
                    return Promise.resolve(new Response('null', {
                        headers: {'Tauri-Response': 'ok', 'Content-Type': 'application/json'}
                    }));
                }
            }
            return fetch(url, options);
        };
        try {
            outside.focus();
            await new Promise(resolve => requestAnimationFrame(resolve));
            const row = document.querySelector('[role=menuitem][aria-keyshortcuts=S]');
            row.click();
            row.click();
            return requests;
        } finally {
            window.fetch = fetch;
            outside.remove();
        }
    })()""")
    assert requests == ["dismiss", "select"], requests
    wait_for(lambda: not visible(tray), "selection after ignored dismissal closes tray")
    settings = wait_for(lambda: find_owned(pid, "设置"), "selection after ignored dismissal opens Settings")
    send_message(settings, 0x0010, 0, 0)

    for dark in (False, True):
        if dark:
            send_message(hwnd, ACTION, 40, 0)
        tray = open_tray(pid, hwnd, ui)
        target = wait_for(lambda: tray_target(port), "tray page")
        check_tray_theme(target, "托盘菜单", dark)
        hover_tray(tray_item_point(target, tray, "托盘菜单", "加载 App 组"))
        check_tray_theme(target, "加载 App 组", dark)
        click(ui.point("#address"))
        wait_for(lambda: not visible(tray), "tray dismisses when clicking another window")
        activate(hwnd)
        ui.click("#more")
        wait_for(lambda: ui.shown("#menu"), "more menu")
        assert ui.eval("document.querySelector('[data-action=theme]').getAttribute('aria-pressed')") == str(dark).lower()
        ui.more("proxy")
        check_tray_theme(target, "代理", dark)
        for label in ("启用代理", "代理设置", "重启实例（使代理生效）"):
            tray_item_point(target, tray, "代理", label)
        assert not active_menu(pid), "proxy opens in the HTML menu host"
        press(0x1B)
        wait_for(lambda: not visible(tray), "proxy menu closes")

    open_tray(pid, hwnd, ui)
    press(0x53)  # S, Settings mnemonic
    settings = wait_for(lambda: panel(port, "scripts"), "dark tray mnemonic opens Settings")
    send_message(wait_for(lambda: find_owned(pid, "设置"), "settings window"), 0x0010, 0, 0)

    def bookmark_point():
        tray = open_tray(pid, hwnd, ui)
        hover_tray(tray_item_point(target, tray, "托盘菜单", "收藏夹"))
        hover_tray(tray_item_point(target, tray, "收藏夹", "Theme & folder"))
        return tray, tray_item_point(target, tray, "Theme & folder", "Tray & bookmark")

    tray, point = bookmark_point()
    right_click(point)
    check_tray_theme(target, "书签操作", True)
    tray_item_point(target, tray, "书签操作", "编辑")
    tray_item_point(target, tray, "书签操作", "删除")
    press(0x1B)
    wait_for(lambda: not visible(tray), "bookmark context menu dismisses on Escape")
    tray, point = bookmark_point()
    click(point, middle=True)
    dialog = wait_for(lambda: find_owned(pid, "删除收藏夹"), "nested tray bookmark middle-click")
    dismiss_dialog(dialog, 6)
    send_message(hwnd, ACTION, 27, 0)
    manager = wait_for(lambda: panel(port, "bookmarks"), "bookmark manager reopened")
    assert ask(manager, "list")[0]["children"] == []

    activate(hwnd)
    anchor = ui.point("#more")
    send_message(hwnd, ACTION, 19, 0)
    wait_for(lambda: not visible(hwnd), "browser hidden before opening tray")
    assert set_cursor(*anchor)
    assert post_message(hwnd, 0x8001, 0, 0x0205)
    tray = wait_for(lambda: find_owned(pid, "TrayChrome 托盘菜单"), "tray opens while browser is hidden")
    click(tray_item_point(target, tray, "托盘菜单", "显示 / 收起窗口"))
    wait_for(lambda: visible(hwnd) and not visible(tray), "tray restores the hidden browser")
    tray = open_tray(pid, hwnd, ui)
    press(0x12, 0x73)  # Alt+F4 closes the menu without destroying the reusable tray window.
    wait_for(lambda: not visible(tray), "Alt+F4 dismisses the tray menu")
    tray = open_tray(pid, hwnd, ui)
    press(0x1B)
    wait_for(lambda: not visible(tray), "tray reopens after Alt+F4")
    print("Menus: HTML tray and nested menus, colors, proxy entries, mnemonic, bookmark gestures and hidden browser restore",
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
                check_tray_animation(proc.pid, hwnd, ui, port)
                check_animation_preference(proc.pid, hwnd, ui, port)

            if only == "corners":
                check_corners(proc.pid, hwnd, port)
                send_message(hwnd, ACTION, 3, 0)
                assert proc.wait(timeout=15) == 0
                _, new_hwnd, new_port = launch()
                ChromeUI(new_port, new_hwnd)
                send_message(new_hwnd, ACTION, 26, 0)
                new_settings = wait_for(lambda: panel(new_port, "scripts"), "reopened Settings")
                wait_for(lambda: manager_radius_is(new_settings, 20), "20px restored after restart", 5)
                assert ask(new_settings, "appearance_get")["radius"] == 20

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

                def check_more_switches():
                    for action, selector in (("zoom", "#zoom-panel"), ("opacity", "#opacity-panel"),
                                             ("bookmarks", "#bookmarks-panel")):
                        if not ui.shown("#menu"):
                            ui.click("#more")
                        wait_for(lambda: ui.shown("#menu"), "More is measured")
                        ui.eval('''(() => {
                            const sheet = window.testSheet = document.querySelector('#sheet');
                            window.testSizes = [];
                            window.testResize?.disconnect();
                            window.testResize = new ResizeObserver(([entry]) =>
                                window.testSizes.push([entry.contentRect.width, entry.contentRect.height]));
                            window.testResize.observe(sheet);
                        })()''')
                        ui.more(action)
                        wait_for(lambda: ui.shown(selector), f"{action} opens from More")
                        assert ui.eval("window.testSheet === document.querySelector('#sheet')"), "sheet persists across a switch"
                        wait_for(lambda: ui.eval("new Set(testSizes.map(size => JSON.stringify(size))).size > 2"),
                                 f"{action} has intermediate sizes")
                        assert viewport() == before, f"{action} keeps the page viewport"
                        ui.eval("testSizes.length = 0")
                        ui.click(selector + " [data-dismiss]")
                        wait_for(lambda: ui.shown("#menu"), f"{action} X returns to More")
                        wait_for(lambda: ui.eval("new Set(testSizes.map(size => JSON.stringify(size))).size > 2"),
                                 f"{action} return has intermediate sizes")
                    ui.more("opacity")
                    wait_for(lambda: ui.shown("#opacity-panel"), "opacity from More")
                    ui.click("#more")
                    wait_for(lambda: ui.shown("#menu"), "More button returns from opacity")
                    press(0x1B)
                    wait_for(lambda: not ui.shown("#sheet"), "More closing handshake completes")

                before = viewport()
                check_more_switches()
                for action, selector in (("zoom", "#zoom-input"), ("opacity", "#opacity-slider")):
                    ui.more(action)
                    check_overlay(selector, above=True)
                    assert viewport() == before, f"{action} keeps the viewport"
                    press(0x1B)
                    wait_for(lambda: not ui.shown(selector), "Escape dismisses quick control")
                ui.more("opacity")
                wait_for(lambda: ui.shown("#opacity-slider"), "opacity reopened")
                x, y, _, _ = ui.rect("#window-content")
                click((x + 25, y + 145))
                wait_for(lambda: not ui.shown("#opacity-slider"), "clicking the WebView dismisses opacity")
                ui.more("address_position")
                wait_for(lambda: ui.eval("!!document.querySelector('[data-dock=top]')"), "toolbar at top")
                before = viewport()
                check_more_switches()
                for action, selector in (("zoom", "#zoom-input"), ("opacity", "#opacity-slider")):
                    ui.more(action)
                    check_overlay(selector, above=False)
                    assert viewport() == before, f"{action} keeps the viewport from the top"
                    press(0x1B)
                    wait_for(lambda: not ui.shown(selector), f"{action} closes")
                send_message(hwnd, ACTION, 5, 0)  # New tab
                left, top, _, bottom = wait_for(lambda: ui.rect("#start-page"), "start page")
                blank = (left + 25, (top + bottom) // 2)
                for click_blank in (click, right_click, lambda point: click(point, middle=True)):
                    ui.click("#more")
                    wait_for(lambda: ui.shown("#menu"), "More on the start page")
                    click_blank(blank)
                    wait_for(lambda: not ui.shown("#sheet"), "start page blank click dismisses More")
                ui.click("#more")
                wait_for(lambda: ui.shown("#menu"), "More is open before clicking the address")
                ui.click("#address")
                wait_for(lambda: not ui.shown("#sheet"), "address click dismisses More")
                assert ui.eval("document.activeElement?.id === 'address'"), "address retains focus"
                print("Quick controls: bottom and top placement, pointer hit testing, outside dismissal, address focus, and unchanged viewport", flush=True)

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
                special_title = 'Same URL & <new> "entry"'
                navigate(port, "/first", "/second")
                navigate(port, "/second", "/first", special_title)
                navigate(port, "/first", "/third")
                activate(hwnd)
                right_click(ui.point("#back"))
                tray = wait_for(lambda: find_owned(proc.pid, "TrayChrome 托盘菜单"), "WebView history menu", 4)
                target = wait_for(lambda: tray_target(port), "history menu WebView")
                wait_for(lambda: menu_labels(target, "后退历史") == [special_title, "/second", "/first"],
                         "back entries include the literal title")
                click_tray_item(target, tray, "后退历史", "/first")
                wait_for(lambda: page(port, "/first"), "jump past a duplicate URL")
                wait_for(lambda: not visible(tray), "back menu closes")
                activate(hwnd)
                right_click(ui.point("#forward"))
                wait_for(lambda: menu_labels(target, "前进历史") == ["/second", special_title, "/third"],
                         "forward entries preserve order")
                click_tray_item(target, tray, "前进历史", "/third")
                wait_for(lambda: page(port, "/third"), "multi-step forward preserves history")
                wait_for(lambda: not visible(tray), "forward menu closes")
                activate(hwnd)
                right_click(ui.point("#forward"))
                time.sleep(0.25)
                assert not visible(tray), "no forward menu at the end of history"
                send_message(hwnd, ACTION, 5, 0)  # new tab, with no back stack
                wait_for(lambda: len([view for view in devtools(port) if view["url"] not in (
                    "http://tauri.localhost/", "http://tauri.localhost/tray.html",
                )]) == 2, "new tab WebView")
                right_click(ui.point("#back"))
                time.sleep(0.25)
                assert not visible(tray), "history must be scoped to the current tab"
                send_message(hwnd, ACTION, 6, 0)

                long_path = "/empty-" + "x" * 160
                navigate(port, "/third", long_path)
                eval_js(page(port, long_path), "document.title = ''")
                navigate(port, long_path, "/list")
                right_click(ui.point("#back"))
                wait_for(lambda: (base + long_path)[:72] + "…" in menu_labels(target, "后退历史"),
                         "empty title uses the truncated URL")
                send_message(hwnd, ACTION, 19, 0)
                wait_for(lambda: not visible(tray), "hiding the main window dismisses history")
                wait_for(lambda: not visible(hwnd), "main window finishes hiding")
                send_message(hwnd, ACTION, 30, 0)
                wait_for(lambda: visible(hwnd), "main window reopens")
                activate(hwnd)
                view = page(port, "/list")
                eval_js(view, """
                    for (let index = 0; index < 105; index++) history.pushState({}, '', '#' + index);
                    true;
                """)
                count = min(100, cdp(view, "Page.getNavigationHistory", {})["currentIndex"])
                assert count >= 40, count
                right_click(ui.point("#back"))
                wait_for(lambda: len(menu_labels(target, "后退历史")) == count, f"{count} history rows")
                assert eval_js(target, """(() => {
                    const menu = document.querySelector('[aria-label="后退历史"]');
                    const { top, bottom } = menu.getBoundingClientRect();
                    menu.scrollTop = menu.scrollHeight;
                    return menu.querySelectorAll('[role=menuitem]').length <= 100 &&
                      top >= 0 && bottom <= innerHeight && menu.scrollTop > 0;
                })()"""), "history scrolls within the work area and is capped at 100 entries"
                send_message(hwnd, ACTION, 5, 0)
                wait_for(lambda: not visible(tray), "switching tabs dismisses history")
                send_message(hwnd, ACTION, 6, 0)
                print("Navigation: WebView labels, repeated URLs, multi-step jumps, scrolling and tab isolation", flush=True)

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
                tray = wait_for(lambda: find_owned(proc.pid, "TrayChrome 托盘菜单"), "WebView tab menu")
                target = wait_for(lambda: tray_target(port), "tab menu WebView")
                check_tray_theme(target, "标签页菜单", True)
                assert menu_labels(target, "标签页菜单") == [
                    "刷新标签页", "复制标签页", "关闭标签页", "关闭其他标签页", "用新窗口打开", "关闭右侧标签页",
                ]
                press(0x1B)
                wait_for(lambda: not visible(tray), "dark tab menu closes")
                send_message(hwnd, ACTION, 40, 0)
                send_message(hwnd, ACTION, 6, 0)
                print("Tabs: title tooltip contains untruncated title and URL, with a dark WebView context menu", flush=True)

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
                first_bookmark = f'#bookmarks-panel [title="{base}/first"]'
                right_click(ui.point(first_bookmark))
                wait_for(lambda: ui.shown("#bookmarks-panel [role=menuitem]"), "themed bookmark context menu")
                click_label(ui.target, "编辑书签")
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
                    wait_for(lambda: ui.eval(f"document.querySelector({json.dumps(first_bookmark)})?.textContent") == "Renamed bookmark",
                             "reopen bookmarks with the new name")
                    click(ui.point(first_bookmark), middle=True)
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
                tray = open_tray(proc.pid, hwnd, ui)
                target = wait_for(lambda: tray_target(port), "tray for editing a bookmark")
                hover_tray(tray_item_point(target, tray, "托盘菜单", "收藏夹"))
                hover_tray(tray_item_point(target, tray, "收藏夹", "Folder"))
                right_click(tray_item_point(target, tray, "Folder", "Inside"))
                click(tray_item_point(target, tray, "书签操作", "编辑"))
                wait_for(lambda: not visible(tray), "tray closes after editing command")
                wait_for(lambda: eval_js(bookmarks, "document.getElementById('bookmark-name')?.value") == "Inside",
                         "tray edit opens the selected bookmark")
                click_label(bookmarks, "取消")
                activate(hwnd)
                send_message(hwnd, ACTION, 24, 0)
                ui.click('#bookmarks-panel [title="Folder"]')
                inside = f'#bookmarks-panel [title="{base}/inside"]'
                ui.click(inside)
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
                wait_for(lambda: ui.shown("#bookmarks-panel"), "light bookmark panel")
                background = "getComputedStyle(document.querySelector('#sheet')).backgroundColor"
                assert ui.eval(background) == "rgb(255, 255, 255)"
                press(0x1B)
                wait_for(lambda: not ui.shown("#bookmarks-panel"), "light bookmark panel closes")
                send_message(hwnd, ACTION, 40, 0)  # Dark theme
                send_message(hwnd, ACTION, 24, 0)
                wait_for(lambda: ui.shown("#bookmarks-panel"), "dark bookmark panel")
                assert ui.eval(background) == "rgb(34, 41, 54)"
                ui.click('#bookmarks-panel [title="Folder"]')
                previous_loads = len(fixture.events.get("/signal/loaded/inside", []))
                ui.click(inside)
                wait_for(lambda: fixture.seen("loaded", "inside", previous_loads + 1), "mouse opens a nested dark bookmark")
                activate(hwnd)
                ui.more("bookmarks")
                quick_bookmark = f'#bookmarks-panel [title="{base}/quick-bookmark"]'
                wait_for(lambda: ui.shown(quick_bookmark), "bookmark panel reopens for keyboard selection")
                ui.eval(f"document.querySelector({json.dumps(quick_bookmark)}).focus()")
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
                select_option(groups, "#app-group", "Overwrite fixture")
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
                wait_for(lambda: eval_js(groups, "document.getElementById('app-group').textContent.trim()") == "Overwrite fixture",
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
                activate(other)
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
    sections = ("tabs", "reopen", "panels", "menus", "corners", "history", "history-write", "bookmarks", "groups", "drafts", "settings", "visibility")
    parser.add_argument("--only", choices=("all", *sections), default="all")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    for section in sections if args.only == "all" else (args.only,):
        check(exe, section)
