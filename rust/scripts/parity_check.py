"""Check Rust tray, settings, and browser controls on a live Windows desktop."""

import argparse
import base64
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
    GDI, USER, bounds, center, class_name, click, collect_windows, drag, element,
    find_main, foreground, key_event, lift, native_text, press, send_message,
    set_cursor, set_text, signature, stop, text, visible, wait_for, window_pid,
)
from library_check import ACTION, ask, capture, click_label, current_rows, devtools, eval_js, panel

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

        def control(hwnd, control_id):
            read_id = signature(USER, "GetDlgCtrlID", C.c_int, W.HWND)
            return next((child for child in collect_windows(hwnd) if read_id(child) == control_id), None)

        def action(hwnd, code):
            send_message(hwnd, ACTION, code, 0)

        def displayed(hwnd, phrase):
            for child in collect_windows(hwnd):
                if visible(child) and phrase in native_text(child):
                    return child
            return None

        def tab_label(hwnd, title):
            return next((child for child in collect_windows(hwnd) if visible(child)
                         and text(child, class_name) == "Button" and native_text(child) == title), None)

        def link_status(hwnd, destination):
            return next((child for child in collect_windows(hwnd) if visible(child)
                         and text(child, class_name) == "Static" and native_text(child) == destination), None)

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
            wait_for(lambda: devtools(port), "WebView2 is ready", 25)
            action(hwnd, 26)
            settings = wait_for(lambda: panel(port, "scripts"), "settings window")
            assert wait_for(lambda: eval_js(settings, """[...document.querySelectorAll('#nav button')]
                .some(button => button.textContent === '窗口设置')"""), "窗口设置 entry")
            click_label(settings, "窗口设置")
            dpi = signature(USER, "GetDpiForWindow", W.UINT, W.HWND)(hwnd)
            wait_for(lambda: eval_js(settings, f"document.getElementById('window-width').value === '{500 * 96 // dpi}'"), "current window size")
            eval_js(settings, """document.getElementById('window-width').value = '620';
                document.getElementById('window-height').value = '510';
                document.getElementById('window-animation').checked = false;""")
            click_label(settings, "应用")
            resized = (55, 65, 55 + 620 * dpi // 96, 65 + 510 * dpi // 96)
            wait_for(lambda: bounds(hwnd) == resized, "saved window dimensions")
            results.append("Window options apply at the active monitor DPI")

            click_label(settings, "外观设置")
            wait_for(lambda: eval_js(settings, "document.getElementById('toolbar-back').checked"), "default toolbar")
            click_label(settings, "隐藏底部栏（清空选择）")
            click_label(settings, "应用")
            more = element(hwnd, "更多")
            back = element(hwnd, "后退")
            wait_for(
                lambda: more and visible(more) and back and not visible(back)
                and bounds(more)[1] - bounds(hwnd)[1] < 34 * dpi // 96,
                "More moved to top",
            )
            click_label(settings, "全部勾选")
            click_label(settings, "应用")
            wait_for(lambda: visible(back) and not visible(more), "all toolbar buttons remove More")
            click_label(settings, "恢复默认底栏")
            eval_js(settings, """document.getElementById('rounded-corners').checked=false;
                  document.querySelector('input[name="icon"][value="feishu"]').checked=true;""")
            click_label(settings, "应用")
            wait_for(lambda: ask(settings, "appearance_get")["icon"] == "feishu", "built-in icon applied")
            region = signature(GDI, "CreateRectRgn", W.HANDLE, C.c_int, C.c_int, C.c_int, C.c_int)(0, 0, 1, 1)
            get_region = signature(USER, "GetWindowRgn", C.c_int, W.HWND, W.HANDLE)
            assert get_region(hwnd, region) == 0, "disabling corners should remove the window region"
            eval_js(settings, """document.getElementById('rounded-corners').checked=true;
                  document.getElementById('corner-radius').value = '18';""")
            click_label(settings, "应用")
            wait_for(lambda: get_region(hwnd, region) > 0, "rounded region restored")
            signature(GDI, "DeleteObject", W.BOOL, W.HANDLE)(region)
            data_uri = "data:image/png;base64," + base64.b64encode(png_image()).decode()
            eval_js(settings, f"cropIcon({json.dumps({'path': str(temp / 'fixture.png'), 'image': data_uri})})")
            click_label(settings, "使用裁剪图标")
            click_label(settings, "应用")
            icon = wait_for(lambda: (app := ask(settings, "appearance_get"))["icon"] == "custom" and app["customIcon"], "cropped icon saved")
            dimensions = struct.unpack(">II", Path(icon).read_bytes()[16:24])
            assert dimensions == (256, 256), dimensions
            capture(output, settings, "appearance")
            results.append("Toolbar presets, live placement, rounded region, built-in and cropped PNG icons")

            click_label(settings, "快捷键")
            wait_for(lambda: eval_js(settings, "document.getElementById('boss-enabled').checked"), "hotkey settings")
            eval_js(settings, """document.getElementById('boss-hotkey').value='Ctrl+Alt+Shift+F7';
                document.getElementById('lock-hotkey').value='';
                document.getElementById('hotkey-media').checked=false;""")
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
            wait_for(lambda: eval_js(settings, "document.getElementById('home-choice').value === 'start'"), "browser settings")
            eval_js(settings, f"""document.getElementById('home-choice').value='custom';
                document.getElementById('home-choice').onchange();
                document.getElementById('home-url').value={json.dumps(base + '/home')};
                document.getElementById('desktop-mode').checked=true;""")
            click_label(settings, "应用")
            wait_for(lambda: ask(settings, "browser_get")["home"] == base + "/home", "saved custom homepage")
            assert not ask(settings, "browser_get")["mobile"]
            ask(settings, "close_settings")
            action(hwnd, 5)
            page = wait_for(lambda: target("/home"), "new tab uses custom homepage")
            wait_for(lambda: eval_js(page, "document.title === 'Parity fixture'"), "home page loaded")
            lift(hwnd, -1)
            foreground(hwnd)
            home_tab = wait_for(lambda: tab_label(hwnd, "Parity fixture"), "homepage tab caption")
            top_link = (resized[0] + 36 * dpi // 96, bounds(home_tab)[3] + 19 * dpi // 96)
            wait_for(lambda: eval_js(page, "document.visibilityState") == "visible", "homepage tab is active")
            set_cursor(*center(hwnd))
            set_cursor(*top_link)
            host = base.removeprefix("http://")
            wait_for(lambda: link_status(hwnd, host + "/popup"), "hover shows link destination")
            set_cursor(*center(hwnd))
            wait_for(lambda: not link_status(hwnd, host + "/popup"), "link status clears when the mouse leaves")
            set_cursor(*top_link)
            wait_for(lambda: link_status(hwnd, host + "/popup"), "pointer returns to the popup link")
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
            wait_for(lambda: tab_label(hwnd, "Script popup"), "script popup is a tab in the TrayChrome window")
            assert eval_js(script_popup, "window.opener.location.pathname") == "/popup"
            eval_js(script_popup, "setTimeout(() => window.close(), 0); true")
            wait_for(lambda: not target("/script-popup") and not tab_label(hwnd, "Script popup"), "script popup closes its tab")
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
                popup_tab = wait_for(lambda: tab_label(hwnd, "Parity fixture"), "popup tab caption")
                top_link = (top_link[0], bounds(popup_tab)[3] + 19 * dpi // 96)
                set_cursor(*center(hwnd))
                if mode == "desktop":
                    wait_for(lambda: not link_status(hwnd, host + "/popup"), "prior link status clears")
                    set_cursor(*top_link)
                    wait_for(lambda: link_status(hwnd, host + external_path), "external URL hover")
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

            def bookmark_menu():
                for window in collect_windows():
                    owner = W.DWORD()
                    window_pid(window, C.byref(owner))
                    if owner.value == proc.pid and visible(window) and text(window, class_name) == "#32768":
                        return window

            foreground(hwnd)
            press(0x11, 0x10, 0x4F)
            wait_for(bookmark_menu, "Ctrl+Shift+O opens the bookmarks menu", 6)
            press(0x1B)
            wait_for(lambda: not bookmark_menu(), "Escape closes the bookmarks menu")
            results.append("Ctrl+Shift+O opens the same bookmark menu as the toolbar button")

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

            action(hwnd, 7)
            address = control(hwnd, 7)
            set_text(address, base + "/slow")
            action(hwnd, 8)
            wait_for(lambda: displayed(hwnd, "正在加载…"), "loading indicator")
            try:
                wait_for(lambda: displayed(hwnd, "网站响应较慢"), "slow-site hint", 8)
            except AssertionError as error:
                captions = [native_text(child) for child in collect_windows(hwnd) if visible(child)]
                raise AssertionError(f"{error}; foreground={text(focused())!r}, captions={captions}") from error
            respond_to_slow.set()
            page = wait_for(lambda: target("/slow"), "slow page")
            wait_for(lambda: not displayed(hwnd, "正在加载…") and not displayed(hwnd, "正在显示网页…"), "loading row collapses")
            results.append("Loading row and slow-site hint collapse after page presentation")

            lift(hwnd, -1)
            foreground(hwnd)
            action(hwnd, 17)
            search = wait_for(lambda: (edit := control(hwnd, 52)) and visible(edit) and edit, "inline find row")
            click(center(search))
            set_text(search, "Fixture match")
            wait_for(lambda: displayed(hwnd, "1/2"), "inline match count")
            press(0x72)
            try:
                wait_for(lambda: displayed(hwnd, "2/2"), "F3 moves to next result")
            except AssertionError as error:
                captions = [native_text(child) for child in collect_windows(hwnd) if visible(child)]
                raise AssertionError(f"{error}; foreground={text(focused())!r}, captions={captions}") from error
            press(0x10, 0x72)
            wait_for(lambda: displayed(hwnd, "1/2"), "Shift+F3 moves to previous result")
            press(0x1B)
            wait_for(lambda: not visible(search), "Escape closes inline find")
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
            default = bounds(hwnd)
            assert default[2] - default[0] == 360 * dpi // 96
            assert default[3] - default[1] == 640 * dpi // 96
            assert default[:2] != translated[:2]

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
            assert bounds(hwnd) == default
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
