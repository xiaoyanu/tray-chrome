"""Check Rust tray, settings, and browser controls on a live Windows desktop."""

import argparse
from contextlib import contextmanager
import ctypes as C
import ctypes.wintypes as W
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import threading
import time
import zlib

from desktop_check import (
    USER, bounds, center, class_name, click, collect_windows, drag,
    find_main, foreground, key_event, lift, native_text, press, send_message,
    set_cursor, signature, stop, text, visible, wait_for, window_pid,
)
from library_check import (
    ACTION, ChromeUI, ask, begin_hotkey_capture, capture, checked, click_label, current_rows, devtools,
    eval_js, fill_control, find_owned as find_manager, hotkey_label, panel, select_icon_file, select_option, set_checked,
)

MAIN_CLASS = "TrayChromeRustPrototype"
PAGE = b"""<!doctype html><meta name=viewport content="width=device-width, initial-scale=1">
<title>Parity fixture</title><style>body {margin:14px; background:rgb(235,242,255)}</style>
<a id=popup href="/popup" target=_blank style="display:block">Open popup</a>
<p>Fixture match</p><p>Fixture match</p>
<script>window.pointerDown=0; addEventListener('pointerdown', () => pointerDown++);</script>"""


def png_image():
    def chunk(kind, data):
        return (struct.pack(">I", len(data)) + kind + data
                + struct.pack(">I", zlib.crc32(kind + data)))
    pixels = b"".join(b"\0" + bytes([220, 40, 80, 255]) * 20 for _ in range(10))
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", 20, 10, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def check_shortcut_icon(path, exe, expected_argument):
    script = """
        [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
        $link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:TRAYCHROME_TEST_LINK)
        [pscustomobject]@{
            TargetPath = $link.TargetPath
            IconLocation = $link.IconLocation
            Arguments = $link.Arguments
        } | ConvertTo-Json -Compress
    """
    output = subprocess.check_output(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", script],
        env=dict(os.environ, TRAYCHROME_TEST_LINK=str(path)), encoding="utf-8-sig",
    )
    link = json.loads(output)
    icon_path, index = link["IconLocation"].rsplit(",", 1)
    assert Path(link["TargetPath"]).resolve() == exe
    assert Path(icon_path.strip()).resolve() == exe and int(index) == 0
    assert expected_argument in link["Arguments"]


@contextmanager
def serving(handler):
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def check(exe, output):
    output.mkdir(parents=True, exist_ok=True)
    extract_icons = signature(C.WinDLL("shell32"), "ExtractIconExW", W.UINT,
                              W.LPCWSTR, C.c_int, C.POINTER(W.HICON), C.POINTER(W.HICON), W.UINT)
    assert extract_icons(str(exe), -1, None, None, 0) == 1, "EXE has an application icon group"
    respond_to_slow = threading.Event()
    external_requested = threading.Event()
    request_agents = []
    external_path = f"/external-{time.time_ns()}"
    external_title = "TrayChrome external test " + external_path.removeprefix("/external-")

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path == "/slow":
                respond_to_slow.wait(10)
            body = PAGE
            if self.path == "/script-popup":
                body = PAGE.replace(b"Parity fixture", b"Script popup")
            elif self.path == external_path:
                request_agents.append(self.headers.get("User-Agent"))
                external_requested.set()
                body = PAGE.replace(b"Parity fixture", external_title.encode())
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            try:
                self.wfile.write(body)
            except ConnectionError:
                pass

    with (tempfile.TemporaryDirectory(prefix="traychrome-parity-", ignore_cleanup_errors=True) as directory,
          serving(Handler) as server):
        temp = Path(directory)
        state = temp / "state"
        base = f"http://127.0.0.1:{server.server_port}"
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        env = dict(os.environ, TRAYCHROME_STATE_DIR=str(state), WEBVIEW2_USER_DATA_FOLDER=str(temp / "webview"),
                   TRAYCHROME_DESKTOP_TEST_PORT=str(port))
        owned = set()
        link_path = None
        results = []

        def target(path):
            return next((view for view in devtools(port) if view["url"] == base + path), None)

        def action(hwnd, code):
            send_message(hwnd, ACTION, code, 0)

        def displayed(hwnd, phrase):
            for child in collect_windows(hwnd):
                if visible(child) and phrase in native_text(child):
                    return child
            return None

        def tab_label(title):
            selector = ui.eval("""(() => {
                const tab = [...document.querySelectorAll('.tab')].find(
                    tab => tab.checkVisibility() && tab.querySelector('.tab-title').textContent === TITLE);
                return tab ? '[data-tab="' + Number(tab.dataset.tab) + '"]' : null;
            })()""".replace("TITLE", json.dumps(title)))
            return ui.rect(selector) if selector else None

        def link_status(destination):
            return ui.shown("#status") and ui.eval("document.querySelector('#status').textContent") == destination

        def launch(*args):
            process = subprocess.Popen([str(exe), *args], env=env, cwd=exe.parent)
            owned.add(process.pid)
            return process

        def find_owned(prior, shown):
            for row in current_rows(state):
                pid = row["pid"]
                if pid not in prior:
                    hwnd = find_main(pid, MAIN_CLASS, shown=shown)
                    if hwnd:
                        owned.add(pid)
                        return pid, hwnd
            return None

        def pending_dialog(pid, expected):
            for window in collect_windows():
                owner = W.DWORD()
                window_pid(window, C.byref(owner))
                if owner.value == pid and visible(window):
                    cls = C.create_unicode_buffer(64)
                    class_name(window, cls, len(cls))
                    if cls.value == "#32770":
                        summary = displayed(window, expected)
                        if summary:
                            return window, native_text(summary)
            return None

        proc = launch("--open", "--size=500x580", "--position", "55,65")
        try:
            hwnd = wait_for(lambda: find_main(proc.pid, MAIN_CLASS), "browser window")
            ui = ChromeUI(port, hwnd)
            action(hwnd, 26)
            settings = wait_for(lambda: panel(port, "scripts"), "settings window")
            assert wait_for(lambda: eval_js(settings, """[...document.querySelectorAll('#nav button')]
                .some(button => button.textContent === '窗口设置')"""), "窗口设置 entry")
            click_label(settings, "窗口设置")
            dpi = signature(USER, "GetDpiForWindow", W.UINT, W.HWND)(hwnd)
            wait_for(lambda: eval_js(settings, f"document.getElementById('window-width').value === '{500 * 96 // dpi}'"), "current window size")
            fill_control(settings, "#window-width", "620")
            fill_control(settings, "#window-height", "510")
            set_checked(settings, "#window-animation", False)
            click_label(settings, "应用")
            resized = (55, 65, 55 + 620 * dpi // 96, 65 + 510 * dpi // 96)
            wait_for(lambda: ui.rect("#window-content") == resized, "saved window dimensions")
            results.append("Window options apply at the active monitor DPI")

            click_label(settings, "外观设置")
            wait_for(lambda: checked(settings, "#toolbar-bookmarks"), "default quick actions")
            click_label(settings, "清空")
            click_label(settings, "应用")
            wait_for(lambda: ask(settings, "appearance_get")["toolbar"] == [], "quick actions clear")
            wait_for(lambda: ui.point("#address")[1] > ui.rect("#window-content")[3] - 75 * dpi // 96, "default bottom navigation")
            set_checked(settings, "#address-at-top", True)
            click_label(settings, "应用")
            wait_for(lambda: ui.point("#address")[1] < ui.rect("#window-content")[1] + 75 * dpi // 96, "navigation moves to top")
            click_label(settings, "全选")
            click_label(settings, "应用")
            wait_for(lambda: "opacity" in ask(settings, "appearance_get")["toolbar"], "quick actions enabled")
            click_label(settings, "恢复默认")
            set_checked(settings, "#address-at-top", False)
            set_checked(settings, "#rounded-corners", False)
            set_checked(settings, "#feishu", True)
            click_label(settings, "应用")
            wait_for(lambda: ask(settings, "appearance_get")["icon"] == "feishu", "built-in icon applied")
            corner = "getComputedStyle(document.getElementById('window-content')).borderTopLeftRadius"
            wait_for(lambda: ui.eval(corner) == "0px", "disabling rounding squares off the content")
            set_checked(settings, "#rounded-corners", True)
            fill_control(settings, "#corner-radius", "18")
            click_label(settings, "应用")
            wait_for(lambda: abs(ui.eval(f"parseFloat({corner})") - 18) <= 0.5,
                     "content uses the configured radius")
            fixture_icon = temp / "fixture.png"
            fixture_icon.write_bytes(png_image())
            click_label(settings, "选择自定义图标")
            select_icon_file(proc.pid, fixture_icon)
            click_label(settings, "使用裁剪图标")
            click_label(settings, "应用")
            icon = wait_for(lambda: (app := ask(settings, "appearance_get"))["icon"] == "custom" and app["customIcon"], "cropped icon saved")
            dimensions = struct.unpack(">II", Path(icon).read_bytes()[16:24])
            assert dimensions == (256, 256), dimensions
            capture(output, settings, "appearance")
            results.append("Toolbar presets, live placement, content corner radius, built-in and cropped PNG icons")

            click_label(settings, "快捷键")
            wait_for(lambda: checked(settings, "#boss-enabled"), "hotkey settings")
            begin_hotkey_capture(settings, "#boss-hotkey")
            press(0x11, 0x12, 0x10, 0x76)
            wait_for(lambda: hotkey_label(settings, "#boss-hotkey") == "Ctrl+Alt+Shift+F7", "boss key recorded")
            eval_js(settings, "document.querySelector('#lock-hotkey + button').click()")
            set_checked(settings, "#hotkey-media", False)
            click_label(settings, "应用")
            wait_for(lambda: ask(settings, "hotkeys_get")["actualBoss"] == "Ctrl+Alt+Shift+F7", "boss key updated")
            assert ask(settings, "hotkeys_get")["actualLock"] == "未绑定"
            capture(output, settings, "hotkeys")
            results.append("Live hotkey registration, disabled lock key and media setting")

            click_label(settings, "关于")
            wait_for(lambda: eval_js(settings, "document.getElementById('about-version').textContent"), "Rust version")
            click_label(settings, "检查更新")
            update_status = wait_for(lambda: eval_js(settings, "!document.getElementById('check-update').disabled && document.getElementById('about-status').textContent"), "GitHub update result", 20)
            if not update_status.startswith("检查更新失败"):
                results.append(f"About and GitHub update check ({update_status})")
            else:
                print(update_status, flush=True)

            click_label(settings, "浏览器设置")
            select_option(settings, "#home-choice", "自定义网址")
            fill_control(settings, "#home-url", base + "/home")
            set_checked(settings, "#desktop-mode", True)
            click_label(settings, "应用")
            wait_for(lambda: ask(settings, "browser_get")["home"] == base + "/home", "saved custom homepage")
            assert not ask(settings, "browser_get")["mobile"]
            manager = wait_for(lambda: find_manager(proc.pid, "设置"), "settings window handle")
            send_message(manager, 0x0010, 0, 0)  # WM_CLOSE, as from the title bar.
            wait_for(lambda: not find_manager(proc.pid, "设置"), "settings closes before testing the browser")
            action(hwnd, 5)

            def custom_home():
                if proc.poll() is not None:
                    log, = (state / "logs").glob(f"TrayChrome-*-{proc.pid}.log")
                    raise AssertionError(f"Browser exited while opening a tab after closing Settings\n{log.read_text(encoding='utf-8')}")
                return target("/home")

            page = wait_for(custom_home, "new tab uses custom homepage")
            wait_for(lambda: eval_js(page, "document.title === 'Parity fixture'"), "home page loaded")
            lift(hwnd, -1)
            foreground(hwnd)
            wait_for(lambda: tab_label("Parity fixture"), "homepage tab caption")
            left, top, _, _ = ui.rect("#window-content")
            top_link = (left + 36 * dpi // 96, top + 26 * dpi // 96)
            wait_for(lambda: eval_js(page, "document.visibilityState") == "visible", "homepage tab is active")
            set_cursor(*center(hwnd))
            set_cursor(*top_link)
            host = base.removeprefix("http://")
            wait_for(lambda: link_status(host + "/popup"), "hover shows link destination")
            set_cursor(*center(hwnd))
            wait_for(lambda: not link_status(host + "/popup"), "link status clears when the mouse leaves")
            set_cursor(*top_link)
            wait_for(lambda: link_status(host + "/popup"), "pointer returns to the popup link")
            click(top_link)
            try:
                popup = wait_for(lambda: target("/popup"), "ordinary popup opens in a new WebView")
            except AssertionError as error:
                pages = [view["url"] for view in devtools(port)]
                clicks = eval_js(page, "window.pointerDown")
                raise AssertionError(f"{error}; page pointer downs={clicks}, WebViews={pages}") from error
            assert target("/home")["id"] == page["id"]
            results.append("Custom home in new tabs, ordinary popup in a separate tab")

            eval_js(popup, """setTimeout(() => {
                const child = window.open('', '_blank');
                if (child) setTimeout(() => { child.location.href = '/script-popup'; }, 100);
            }, 0); true""")
            script_popup = wait_for(lambda: target("/script-popup"), "script opens a blank popup and navigates it")
            wait_for(lambda: tab_label("Script popup"), "script popup is a tab in the TrayChrome window")
            assert eval_js(script_popup, "window.opener.location.pathname") == "/popup"
            eval_js(script_popup, "setTimeout(() => window.close(), 0); true")
            wait_for(lambda: not target("/script-popup") and not tab_label("Script popup"), "script popup closes its tab")
            assert target("/popup")["id"] == popup["id"]
            results.append("A script popup opens as a tab, keeps its opener and can close itself")

            focused = signature(USER, "GetForegroundWindow", W.HWND)
            for mode in ("desktop", "mobile"):
                if mode == "mobile":
                    action(hwnd, 31)
                    wait_for(lambda: (view := target("/popup")) and
                             eval_js(view, "document.readyState === 'complete' && navigator.maxTouchPoints > 0"),
                             "popup reloaded in mobile mode")
                    popup = target("/popup")
                wait_for(lambda: eval_js(popup, "document.visibilityState") == "visible", "popup tab becomes active")
                eval_js(popup, f"""(() => {{
                    const link = document.getElementById('popup');
                    link.removeAttribute('target');
                    link.href = {json.dumps(external_path)};
                }})()""")
                wait_for(lambda: tab_label("Parity fixture"), "popup tab caption")
                set_cursor(*center(hwnd))
                if mode == "desktop":
                    wait_for(lambda: not link_status(host + "/popup"), "prior link status clears")
                    set_cursor(*top_link)
                    wait_for(lambda: link_status(host + external_path), "external URL hover")
                external_requested.clear()
                key_event(0x11, 0, 0, 0)
                key_event(0x10, 0, 0, 0)
                try:
                    click(top_link)
                finally:
                    key_event(0x10, 0, 2, 0)
                    key_event(0x11, 0, 2, 0)
                assert external_requested.wait(10), f"default browser did not request the URL in {mode} mode"
                try:
                    external_window = wait_for(lambda: next((window for window in collect_windows()
                        if visible(window) and external_title in text(window)), None),
                        f"default browser shows the link in {mode} mode")
                except AssertionError as error:
                    assert not target(external_path), f"link opened inside TrayChrome in {mode} mode"
                    raise AssertionError(f"{error}; request agents={request_agents}") from error
                try:
                    assert not target(external_path), "the external link also opened in TrayChrome"
                finally:
                    foreground(external_window)
                    if focused() == external_window and external_title in text(external_window):
                        press(0x11, 0x57)
                        wait_for(lambda: not visible(external_window) or external_title not in text(external_window),
                                 "external test tab closes")
                foreground(hwnd)
            action(hwnd, 31)
            results.append("Real mouse hover shows link status and Ctrl+Shift+click opens the system browser in desktop and mobile modes")

            foreground(hwnd)
            press(0x11, 0x10, 0x4F)
            wait_for(lambda: ui.shown("#bookmarks-panel"), "Ctrl+Shift+O opens the bookmarks panel")
            press(0x1B)
            wait_for(lambda: not ui.shown("#bookmarks-panel"), "Escape closes the bookmarks panel")
            ui.more("bookmarks")
            wait_for(lambda: ui.shown("#bookmarks-panel"), "quick action opens the same bookmarks panel")
            press(0x1B)
            wait_for(lambda: ui.shown("#menu"), "Escape returns to More")
            press(0x1B)
            wait_for(lambda: not ui.shown("#menu"), "More closes")
            results.append("Bookmark shortcut, quick action and Escape use the themed in-window panel")

            def devtools_window():
                return next((window for window in collect_windows()
                             if visible(window) and "DevTools" in text(window)
                             and base.removeprefix("http://") in text(window)), None)

            click(center(hwnd))
            press(0x7B)
            tools = wait_for(devtools_window, "F12 opens the active tab's developer tools")
            send_message(tools, 0x0010, 0, 0)
            wait_for(lambda: not devtools_window(), "DevTools closes")
            foreground(hwnd)
            results.append("F12 opens DevTools for the active WebView")

            ui.navigate(base + "/slow")
            status = lambda: ui.eval("document.querySelector('#status').textContent")
            wait_for(lambda: "正在加载" in status(), "loading indicator")
            wait_for(lambda: "网站响应较慢" in status(), "slow-site hint", 8)
            respond_to_slow.set()
            page = wait_for(lambda: target("/slow"), "slow page")
            wait_for(lambda: not ui.shown("#status"), "loading caption disappears")
            results.append("Loading and slow-site feedback disappear after page presentation")

            lift(hwnd, -1)
            foreground(hwnd)
            action(hwnd, 17)
            wait_for(lambda: ui.shown("#find"), "inline find row")
            ui.click("#find")
            ui.fill("#find", "Fixture match")
            wait_for(lambda: ui.value("#find-count") == "1/2", "inline match count")
            press(0x72)
            wait_for(lambda: ui.value("#find-count") == "2/2", "F3 moves to next result")
            press(0x10, 0x72)
            wait_for(lambda: ui.value("#find-count") == "1/2", "Shift+F3 moves to previous result")
            press(0x1B)
            wait_for(lambda: not ui.shown("#find"), "Escape closes inline find")
            results.append("Inline find highlights matches and responds to F3, Shift+F3 and Escape")

            action(hwnd, 16)
            before = bounds(hwnd)
            x, y = center(hwnd)
            key_event(0x12, 0, 0, 0)
            try:
                drag((x, y), (x + 95, y + 62))
            finally:
                key_event(0x12, 0, 2, 0)
            translated = (before[0] + 95, before[1] + 62, before[2] + 95, before[3] + 62)
            wait_for(lambda: bounds(hwnd) == translated, "Alt-drag across the WebView")
            assert eval_js(page, "window.pointerDown") == 0, "Alt-drag passed the down event to the page"
            action(hwnd, 16)
            press(0x11, 0x12, 0x10, 0x76)
            wait_for(lambda: not visible(hwnd), "new boss key hides window")
            press(0x11, 0x12, 0x10, 0x76)
            wait_for(lambda: visible(hwnd), "new boss key brings it back")
            lift(hwnd, -2)
            results.append("Alt-drag moves a clean window without clicking the WebView and changed hotkey toggles it")

            baseline = set(owned)
            action(hwnd, 47)
            child, child_window = wait_for(lambda: find_owned(baseline, False), "new tray instance")
            assert not visible(child_window)
            action(child_window, 3)
            wait_for(lambda: all(row["pid"] != child for row in current_rows(state)), "child instance closed")
            action(hwnd, 45)
            default = ui.rect("#window-content")
            assert default[2] - default[0] == 360 * dpi // 96
            assert default[3] - default[1] == 640 * dpi // 96
            assert bounds(hwnd)[:2] != translated[:2]

            marker = f"Parity desktop {proc.pid}"
            eval_js(page, f"document.title={json.dumps(marker)}")
            shortcut = signature(USER, "PostMessageW", W.BOOL, W.HWND, W.UINT, W.WPARAM, W.LPARAM)
            assert shortcut(hwnd, ACTION, 46, 0)
            dialog, report = wait_for(lambda: pending_dialog(proc.pid, "桌面快捷方式已创建"), "tray shortcut confirmation")
            link_path = Path(report.splitlines()[-1])
            assert link_path.is_file() and marker in link_path.name
            check_shortcut_icon(link_path, exe, "--url")
            send_message(dialog, 0x0010, 0, 0)
            results.append("Tray adds an instance, resets window position, and creates a page shortcut with the embedded icon")

            assert shortcut(hwnd, ACTION, 48, 0)
            assert proc.wait(timeout=12) == 0
            log, = (state / "logs").glob(f"TrayChrome-*-{proc.pid}.log")
            diagnostics = log.read_text(encoding="utf-8")
            assert "Startup" in diagnostics and "Exit" in diagnostics, diagnostics
            restarted, hwnd = wait_for(lambda: find_owned(owned, True), "replacement process", 22)
            assert restarted != proc.pid
            wait_for(lambda: (view := target("/slow")) and eval_js(view, "document.visibilityState") == "visible", "active tab restored after tray restart")
            assert ChromeUI(port, hwnd).rect("#window-content") == default
            assert target("/home")
            action(hwnd, 26)
            settings = wait_for(lambda: panel(port, "scripts"), "settings after restart")
            assert ask(settings, "appearance_get")["customIcon"] == icon
            assert ask(settings, "hotkeys_get")["actualBoss"] == "Ctrl+Alt+Shift+F7"
            ask(settings, "close_settings")
            group = temp / "external group.json"
            group.write_text(json.dumps({"Apps": [{"Url": base + "/from-group"}]}), encoding="utf-8")
            launcher = launch(f"--app-group={group}")
            assert launcher.wait(timeout=35) == 0
            group_pid, group_window = wait_for(lambda: find_owned(owned, False), "external app group launches child")
            assert group_pid not in (restarted, launcher.pid) and not visible(group_window)
            wait_for(lambda: target("/from-group"), "external group page")
            action(group_window, 3)
            action(hwnd, 3)
            results.append("Tray restart preserves selected tab, settings and icon, and --app-group reads an external JSON")
            results.append("Startup and exit are written to the instance diagnostic log")
        finally:
            if link_path is not None:
                link_path.unlink(missing_ok=True)
            respond_to_slow.set()
            for pid in owned:
                current = find_main(pid, MAIN_CLASS, shown=False)
                if current:
                    send_message(current, ACTION, 3, 0)
            stop(proc)
        (output / "parity-check.json").write_text(json.dumps(results, ensure_ascii=False, indent=2), encoding="utf-8")
        print(json.dumps(results, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    check(args.exe.resolve(), args.output.resolve())
