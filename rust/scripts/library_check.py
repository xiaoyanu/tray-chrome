"""Exercise Windows manager entry points and their real WebView2 message bridge."""

import argparse
import base64
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from urllib.request import urlopen

from desktop_check import (
    C, Fixture, W, collect_windows, find_main, send_message,
    signature, stop, text, visible, wait_for, window_pid, USER, class_name,
)

ACTION = 0x8002
OPEN_PANEL = 0x8007
WEB_EVAL = """
const [endpoint, payload] = process.argv.slice(1);
const request = JSON.parse(Buffer.from(payload,'base64').toString('utf8'));
const ws = new WebSocket(endpoint);
const timer = setTimeout(() => { console.error('CDP request timed out'); process.exit(2); }, 9000);
ws.addEventListener('open', () => ws.send(JSON.stringify({
  id:1,...request
})));
ws.addEventListener('message', e => {
  const reply=JSON.parse(e.data);
  if(reply.id!==1) return;
  clearTimeout(timer); ws.close();
  const {result,exceptionDetails}=reply.result || {};
  const error=reply.error || exceptionDetails;
  if(error) { console.error(error.exception?.description || error.text || error.message); process.exitCode=1; }
  else console.log(JSON.stringify(request.method === 'Runtime.evaluate' ? (result?.value ?? null) : reply.result));
});
ws.addEventListener('error', e => { console.error(e.message || 'CDP connection failed'); process.exit(2); });
"""
SCRIPT = """// ==UserScript==
// @name TrayChrome migration check
// @namespace https://example.test/
// @version 1
// @match http://127.0.0.1/*
// @run-at document-start
// @grant GM_openInTab
// @grant GM.openInTab
// ==/UserScript==
window.trayChromeMigrationCheck = document.readyState;
window.openScriptTab = (url, active) => GM.openInTab(url, {active});
"""


def find_owned(pid, caption):
    for hwnd in collect_windows():
        owner = W.DWORD()
        window_pid(hwnd, C.byref(owner))
        if owner.value == pid and visible(hwnd) and text(hwnd) == caption:
            return hwnd
    return None


def cdp(target, method, params):
    payload = base64.b64encode(json.dumps({"method": method, "params": params}).encode()).decode()
    result = subprocess.run(
        ["node", "-e", WEB_EVAL, target["webSocketDebuggerUrl"], payload],
        capture_output=True, text=True, encoding="utf-8", timeout=12,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    if result.returncode:
        raise AssertionError(f"{method}: {result.stderr.strip()}")
    return json.loads(result.stdout)


def eval_js(target, code):
    return cdp(target, "Runtime.evaluate", {"expression": code, "awaitPromise": True, "returnByValue": True})


def capture(output, target, name):
    result = cdp(target, "Page.captureScreenshot", {"format": "png", "captureBeyondViewport": False})
    image = base64.b64decode(result["data"])
    assert image[:8] == bytes([137, 80, 78, 71, 13, 10, 26, 10])
    (output / (name + ".png")).write_bytes(image)


def devtools(port):
    try:
        with urlopen(f"http://127.0.0.1:{port}/json/list", timeout=0.4) as response:
            return [target for target in json.load(response) if target["type"] == "page"]
    except (OSError, ValueError):
        return []


class ChromeUI:
    def __init__(self, port, hwnd):
        self.hwnd = hwnd
        self.target = wait_for(lambda: next(
            (target for target in devtools(port) if target.get("url") == "http://tauri.localhost/"), None
        ), "Tauri toolbar")
        wait_for(lambda: self.eval("document.documentElement.dataset.ready"), "Tauri toolbar ready")

    def eval(self, code):
        return eval_js(self.target, code)

    def shown(self, selector):
        return self.eval(f"document.querySelector({json.dumps(selector)})?.checkVisibility()")

    def value(self, selector):
        return self.eval(f"document.querySelector({json.dumps(selector)})?.value")

    def fill(self, selector, value):
        fill_control(self.target, selector, value)

    def activate(self, selector):
        return self.eval(f"""(() => {{
            const node = document.querySelector({json.dumps(selector)});
            if (!node?.checkVisibility() || node.disabled) return false;
            node.click();
            return true;
        }})()""")

    def navigate(self, value):
        self.fill("#address", value)
        self.eval("document.querySelector('#address-form').requestSubmit()")

    def rect(self, selector):
        from desktop_check import bounds

        rect = self.eval(f"""(() => {{
            const node = document.querySelector({json.dumps(selector)});
            if (!node?.checkVisibility()) return null;
            const r = node.getBoundingClientRect();
            return [r.left, r.top, r.right, r.bottom].map(value => value * devicePixelRatio);
        }})()""")
        if rect is None:
            return None
        left, top, _, _ = bounds(self.hwnd)
        return tuple(round(value) + (left if index % 2 == 0 else top)
                     for index, value in enumerate(rect))

    def point(self, selector):
        left, top, right, bottom = wait_for(lambda: self.rect(selector), f"visible {selector}")
        return (left + right) // 2, (top + bottom) // 2

    def click(self, selector):
        from desktop_check import click

        click(self.point(selector))

    def more(self, name):
        if not self.shown("#menu"):
            self.click("#more")
        selector = f'#menu [data-action="{name}"]'
        wait_for(lambda: self.shown(selector), f"menu action {name}")
        self.eval(f"document.querySelector({json.dumps(selector)}).scrollIntoView({{block: 'nearest'}})")
        self.click(selector)


def panel(port, name):
    for target in devtools(port):
        if target.get("url") != "http://tauri.localhost/manager.html":
            continue
        try:
            if eval_js(target, "document.documentElement.dataset.panel") == name:
                return target
        except (AssertionError, OSError):
            pass
    return None


def ask(target, op, args=None):
    return eval_js(target, f"request({json.dumps(op)}, {json.dumps(args or {})})")


def click_label(target, label):
    value = json.dumps(label)
    wait_for(lambda: eval_js(target, f"""(() => {{
        const node = [...document.querySelectorAll('button, [role=menuitem]')]
            .find(node => node.textContent === {value} && node.checkVisibility() && !node.disabled);
        if (!node) return false;
        if (node.getAttribute('aria-haspopup') === 'menu') {{
            node.dispatchEvent(new PointerEvent('pointerdown', {{bubbles: true, button: 0, pointerType: 'mouse'}}));
        }} else node.click();
        return true;
    }})()"""), "click " + label)


def begin_hotkey_capture(target, selector):
    eval_js(target, f"document.querySelector({json.dumps(selector)}).focus(); "
                    f"document.querySelector({json.dumps(selector)}).click()")
    wait_for(lambda: eval_js(target, f"document.querySelector({json.dumps(selector)})"
                                    ".closest('.grid').textContent.includes('正在录制')"),
             "hotkey capture ready")


def hotkey_label(target, selector):
    return eval_js(target, f"[...document.querySelectorAll({json.dumps(selector + ' kbd')})]"
                           ".map(key => key.textContent).join('+')")


def record_occupied_hotkey(target, selector):
    # A real key press would go to the process holding this shortcut.
    begin_hotkey_capture(target, selector)
    eval_js(target, """(() => {
        for (const type of ['keydown', 'keyup']) {
            document.activeElement.dispatchEvent(new KeyboardEvent(type, {
                code: 'F11', ctrlKey: true, altKey: true, shiftKey: true, bubbles: true, cancelable: true,
            }));
        }
    })()""")
    wait_for(lambda: hotkey_label(target, selector) == "Ctrl+Alt+Shift+F11", "shortcut recorded")


def fill_control(target, selector, value):
    eval_js(target, f"""(() => {{
        const node = document.querySelector({json.dumps(selector)});
        const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(node), 'value').set;
        setter.call(node, {json.dumps(value)});
        node.dispatchEvent(new Event(node.matches('select') ? 'change' : 'input', {{bubbles: true}}));
    }})()""")


def select_option(target, selector, label):
    wait_for(lambda: eval_js(target, f"""(() => {{
        const trigger = document.querySelector({json.dumps(selector)});
        if (!trigger?.checkVisibility() || trigger.disabled) return false;
        trigger.focus();
        trigger.dispatchEvent(new KeyboardEvent('keydown', {{key: 'ArrowDown', bubbles: true, cancelable: true}}));
        return true;
    }})()"""), "open " + selector)
    wait_for(lambda: eval_js(target, f"""(() => {{
        const option = [...document.querySelectorAll('[role=listbox] [role=option]')]
            .find(node => node.textContent.trim() === {json.dumps(label)} && node.checkVisibility());
        if (!option) return false;
        option.focus();
        option.dispatchEvent(new KeyboardEvent('keydown', {{key: 'Enter', bubbles: true, cancelable: true}}));
        return true;
    }})()"""), "select " + label)


def checked(target, selector):
    return eval_js(target, f"document.querySelector({json.dumps(selector)})?.getAttribute('aria-checked') === 'true'")


def set_checked(target, selector, value):
    if checked(target, selector) != value:
        eval_js(target, f"document.querySelector({json.dumps(selector)}).click()")


def select_icon_file(pid, path):
    from desktop_check import collect_windows, set_text, visible

    find_item = signature(USER, "GetDlgItem", W.HWND, W.HWND, C.c_int)
    dialog = wait_for(lambda: find_owned(pid, "打开"), "native file picker")
    filename = wait_for(lambda: find_item(dialog, 1148), "file name control")
    editor = wait_for(lambda: next((c for c in collect_windows(filename) if text(c, class_name) == "Edit"), None),
                      "file name editor")
    set_text(editor, str(path))
    send_message(wait_for(lambda: find_item(dialog, 1), "open file button"), 0xF5, 0, 0)
    wait_for(lambda: not visible(dialog), "file dialog closes")


def current_rows(root):
    result = []
    for path in (root / "instances").glob("*.json"):
        if path.stem.isdigit():
            try:
                result.append(json.loads(path.read_text(encoding="utf-8")))
            except (ValueError, OSError):
                pass
    return result


def feature_check(exe, output):
    output.mkdir(parents=True, exist_ok=True)
    socket_handle = socket.socket()
    socket_handle.bind(("127.0.0.1", 0))
    port = socket_handle.getsockname()[1]
    socket_handle.close()
    temp = Path(tempfile.mkdtemp(prefix="traychrome-library-"))
    root = temp / "state"
    env = os.environ.copy()
    env["WEBVIEW2_USER_DATA_FOLDER"] = str(temp / "webview")
    env["TRAYCHROME_DESKTOP_TEST_PORT"] = str(port)
    env["TRAYCHROME_STATE_DIR"] = str(root)
    fixture = Fixture()
    base_handler = fixture.server.RequestHandlerClass

    class Handler(base_handler):
        def do_GET(self):
            if self.path != "/migration.user.js":
                return super().do_GET()
            data = SCRIPT.encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/javascript")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    fixture.server.RequestHandlerClass = Handler
    url = fixture.url + "/library"
    proc = subprocess.Popen(
        [str(exe), "--url", url, "--position", "200,190", "--size", "850x680",
         "--instance-hotkey", "Ctrl+Alt+Shift+F9", "--lock-hotkey", "Ctrl+Alt+Shift+F10"],
        env=env, cwd=exe.parent,
    )
    check = []
    children = []
    try:
        hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype"), "browser ready")
        wait_for(lambda: fixture.seen("ready", "library"), "fixture loaded", 25)
        wait_for(lambda: any(row["pid"] == proc.pid for row in current_rows(root)), "instance published")
        wait_for(lambda: (root / "history.json").is_file(), "history written")
        send_message(hwnd, ACTION, 29, 0)  # The command selected by Ctrl+D and the bookmark menu.
        assert (root / "Bookmarks.chrome.json").is_file()
        send_message(hwnd, OPEN_PANEL, 27, 0)
        wait_for(lambda: find_owned(proc.pid, "书签管理器"), "bookmark manager window")
        bookmarks = wait_for(lambda: panel(port, "bookmarks"), "bookmark manager WebView")
        wait_for(lambda: "Browser fixture" in eval_js(bookmarks, "document.getElementById('rows').innerText"), "bookmark rendered")
        click_label(bookmarks, "新建文件夹")
        wait_for(lambda: eval_js(bookmarks, "document.querySelector('[role=dialog]')?.checkVisibility()"), "folder editor")
        fill_control(bookmarks, "#bookmark-name", "迁移目录")
        click_label(bookmarks, "保存")
        wait_for(lambda: "迁移目录" in eval_js(bookmarks, "document.getElementById('rows').innerText"), "created folder rendered")
        bookmark_tree = ask(bookmarks, "list")
        folder = next(node for node in bookmark_tree if node["name"] == "迁移目录")
        imported = ask(bookmarks, "import_html", {"parent": folder["id"], "html":
            '<DL><DT><A HREF="' + fixture.url + '/bookmarked">导入 &amp; 测试</A></DL>'})
        assert imported["imported"] == 1
        assert "导入 &amp; 测试" in ask(bookmarks, "export_html")
        capture(output, bookmarks, "bookmarks")
        ask(bookmarks, "open_url", {"url": fixture.url + "/bookmarked"})
        wait_for(lambda: fixture.seen("ready", "bookmarked"), "bookmark opened in browser")
        check.append("bookmark save, manager tree/folder, HTML import/export, and current-tab navigation")

        ui = ChromeUI(port, hwnd)
        assert ui.activate("#more")
        wait_for(lambda: ui.activate('#menu [data-action="history"]'), "history button")
        wait_for(lambda: find_owned(proc.pid, "历史记录"), "toolbar opened history")
        history = wait_for(lambda: panel(port, "history"), "history WebView")
        wait_for(lambda: "/bookmarked" in eval_js(history, "document.getElementById('rows').innerText"), "record rendered")
        capture(output, history, "history")
        click_label(history, "清空历史")
        wait_for(lambda: eval_js(history, "document.querySelector('[role=dialog]')?.checkVisibility()"), "clear history dialog")
        click_label(history, "确认清空")
        wait_for(lambda: json.loads((root / "history.json").read_text(encoding="utf-8")) == [], "history clear")
        check.append("successful website visits, history button, confirmation and clearing")

        ui.navigate(fixture.url + "/migration.user.js")
        wait_for(lambda: find_owned(proc.pid, "设置"), "script install opens settings")
        scripts = wait_for(lambda: panel(port, "scripts"), "scripts settings WebView")
        wait_for(lambda: eval_js(scripts, "document.querySelector('[role=dialog] h2')?.textContent") == "确认安装用户脚本", "script preview")
        click_label(scripts, "安装")
        wait_for(lambda: "TrayChrome migration check" in eval_js(scripts, "document.getElementById('rows').innerText"), "script saved")
        capture(output, scripts, "scripts")
        send_message(hwnd, ACTION, 11, 0)
        def page():
            return next((target for target in devtools(port) if target.get("url") == fixture.url + "/bookmarked"), None)
        browser = wait_for(page, "browser target")
        wait_for(lambda: eval_js(browser, "window.trayChromeMigrationCheck") == "loading", "document-start script")
        ask(scripts, "close_settings")
        eval_js(browser, "window.openScriptTab('/script-background', false)")
        background = wait_for(lambda: next((target for target in devtools(port)
            if target["url"] == fixture.url + "/script-background"), None), "script background tab")
        wait_for(lambda: eval_js(background, "document.readyState") == "complete", "background tab loaded")
        assert eval_js(browser, "document.visibilityState") == "visible", "background open moved focus off the current tab"
        assert eval_js(background, "document.visibilityState") == "hidden"
        eval_js(browser, "window.openScriptTab('/script-foreground', true)")
        foreground = wait_for(lambda: next((target for target in devtools(port)
            if target["url"] == fixture.url + "/script-foreground"), None), "script foreground tab")
        wait_for(lambda: eval_js(foreground, "document.visibilityState") == "visible", "script activates foreground tab")
        send_message(hwnd, ACTION, 6, 0)
        send_message(hwnd, ACTION, 6, 0)
        wait_for(lambda: eval_js(browser, "document.visibilityState") == "visible", "original tab active again")
        send_message(hwnd, ACTION, 26, 0)
        scripts = wait_for(lambda: panel(port, "scripts"), "scripts settings reopened")
        wait_for(lambda: eval_js(scripts, "document.querySelector('#rows [role=switch]') != null"), "script row ready")
        set_checked(scripts, "#rows [role=switch]", False)
        wait_for(lambda: ask(scripts, "list")[0]["enabled"] is False, "disabled script persisted")
        send_message(hwnd, ACTION, 11, 0)
        wait_for(lambda: fixture.seen("ready", "bookmarked", 3), "disabled script page reloaded")
        assert eval_js(browser, "window.trayChromeMigrationCheck") is None
        check.append("script URL intercepted, preview/confirmation, document-start injection, foreground/background tabs, disable on reload")

        click_label(scripts, "App 组")
        wait_for(lambda: find_owned(proc.pid, "App 组管理"), "App group window")
        groups = wait_for(lambda: panel(port, "groups"), "App groups WebView")
        assert any(row["pid"] == proc.pid for row in ask(groups, "current")["rows"])
        group = ask(groups, "create", {"name": "迁移测试组", "entries": [
            {"url": fixture.url + "/app-one", "tabs": [fixture.url + "/app-one-tab"], "clean": True, "width": 360, "height": 450},
            {"url": fixture.url + "/app-two", "width": 380, "height": 460}
        ]})
        assert len(ask(groups, "export", {"id": group["id"]})["Apps"]) == 2
        copied = ask(groups, "import", {"document": {"Name": "来自 CSharp", "Apps": [{"Url": url}]}})
        assert ask(groups, "get", {"id": copied["id"]})[0]["url"] == url
        click_label(groups, "刷新")
        select_option(groups, "#app-group", group["name"])
        wait_for(lambda: "/app-two" in eval_js(groups, "document.getElementById('rows').innerText"), "group row rendered")
        capture(output, groups, "app-groups")
        click_label(groups, "加载组")
        assert proc.wait(timeout=30) == 0
        children = wait_for(lambda: [row for row in current_rows(root) if row["pid"] != proc.pid] if len([row for row in current_rows(root) if row["pid"] != proc.pid]) == 2 else None, "both child apps ready", 15)
        assert all(not row["visible"] for row in children)
        check.append("App group created/exported, loaded both hidden instances, original exited after readiness")
        output.mkdir(parents=True, exist_ok=True)
        report = {"checks": check, "group_children": len(children)}
        (output / "library-check.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
        print(json.dumps(report, ensure_ascii=False, indent=2))
    finally:
        stop(proc)
        for row in current_rows(root):
            hwnd = row["window"]
            owner = W.DWORD()
            window_pid(hwnd, C.byref(owner))
            if owner.value == row["pid"] and text(hwnd, class_name) == "TrayChromeRustPrototype":
                post = signature(USER, "PostMessageW", W.BOOL, W.HWND, W.UINT, W.WPARAM, W.LPARAM)
                post(hwnd, ACTION, 3, 0)
        time.sleep(0.2)
        fixture.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    feature_check(args.exe.resolve(), args.output.resolve())
