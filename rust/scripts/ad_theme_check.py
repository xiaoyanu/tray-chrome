"""Exercise ad filtering and both themes through a real WebView2 window."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading

from desktop_check import bounds, element, find_main, foreground, lift, rgb, send_message, stop, wait_for
from library_check import ACTION, capture, click_label, devtools, eval_js, find_owned, panel

THEME, ADS, AD_SETTINGS = 40, 41, 42
PAGE = b"""<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<title>TrayChrome appearance fixture</title>
<style>
  body {color: #111; background: #fff; font: 22px sans-serif}
  @media (prefers-color-scheme: dark) { body {color: #eee; background: #222} }
</style>
<h1>Appearance fixture</h1>"""


def check(exe, output):
    output.mkdir(parents=True, exist_ok=True)
    requests = set()
    request_index = 0

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            requests.add(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(PAGE)))
            self.end_headers()
            self.wfile.write(PAGE)

    def start(profile, url, root):
        with socket.socket() as port_socket:
            port_socket.bind(("127.0.0.1", 0))
            port = port_socket.getsockname()[1]
        env = dict(
            os.environ,
            WEBVIEW2_USER_DATA_FOLDER=str(root / profile),
            TRAYCHROME_STATE_DIR=str(root / "state"),
            TRAYCHROME_DESKTOP_TEST_PORT=str(port),
        )
        proc = subprocess.Popen(
            [str(exe), "--url", url, "--size", "650x540", "--position", "135,125",
             "--instance-hotkey", "Ctrl+Alt+Shift+F9", "--lock-hotkey", "Ctrl+Alt+Shift+F10"],
            env=env, cwd=exe.parent,
        )
        return proc, port

    def action(hwnd, command):
        send_message(hwnd, ACTION, command, 0)

    def open_page(proc, port, url):
        hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype"), "browser window")
        page = wait_for(
            lambda: next((item for item in devtools(port) if item["url"] == url), None),
            "fixture page",
            24,
        )
        wait_for(lambda: eval_js(page, "document.readyState") == "complete", "fixture loaded")
        return hwnd, page

    def request(page, path):
        nonlocal request_index
        request_index += 1
        unique = f"{path}?check={request_index}"
        status = eval_js(page, f"fetch({json.dumps(unique)}, {{cache:'no-store'}}).then(res => res.status)")
        return status, unique in requests

    def dark_mode(target):
        return eval_js(target, "matchMedia('(prefers-color-scheme: dark)').matches")

    def wait_theme(hwnd, page, dark):
        wait_for(lambda: dark_mode(page) == dark, f"page {'dark' if dark else 'light'} preference")
        more = element(hwnd, "更多")
        lift(hwnd, -1)
        foreground(hwnd)
        left, top, _, _ = bounds(more)
        point = left + 4, top + 6
        expected = (45, 95) if dark else (215, 255)
        wait_for(
            lambda: all(expected[0] <= component <= expected[1] for component in rgb(point)),
            "native toolbar changed theme",
        )

    with (
        tempfile.TemporaryDirectory(prefix="traychrome-ad-theme-", ignore_cleanup_errors=True) as tmp,
        ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server,
    ):
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        root = Path(tmp)
        base = f"http://127.0.0.1:{server.server_port}"
        url = base + "/fixture"
        proc = None
        try:
            proc, port = start("webview", url, root)
            hwnd, page = open_page(proc, port, url)
            wait_theme(hwnd, page, False)
            capture(output, page, "page-light")
            assert request(page, "/ads/baseline") == (200, True)

            action(hwnd, ADS)
            assert request(page, "/ads/blocked") == (204, False)
            assert request(page, "/uploads/ordinary") == (200, True)

            action(hwnd, THEME)
            wait_theme(hwnd, page, True)
            capture(output, page, "page-dark")
            action(hwnd, AD_SETTINGS)
            settings = wait_for(lambda: panel(port, "scripts"), "settings window")
            wait_for(
                lambda: eval_js(settings, """!document.getElementById('ad-settings').hidden
                    && document.getElementById('ad-enabled').checked"""),
                "ad settings tab reflects tray switch",
            )
            wait_for(lambda: dark_mode(settings), "settings uses dark theme")
            capture(output, settings, "ad-settings-dark")
            block_rule = json.dumps(f"|{base}/sponsored-pixel^")
            eval_js(settings, f"""document.getElementById('ad-rules').value += String.fromCharCode(10) + {block_rule};
                document.getElementById('ad-allow').value = '/ads/approved';""")
            click_label(settings, "应用")
            wait_for(lambda: request(page, "/sponsored-pixel") == (204, False), "custom blocking rule active")
            assert request(page, "/ads/approved") == (200, True)
            assert request(page, "/ads/blocked") == (204, False)

            action(hwnd, ADS)
            assert request(page, "/sponsored-pixel") == (200, True)
            action(hwnd, ADS)
            assert request(page, "/sponsored-pixel") == (204, False)

            click_label(settings, "加载默认规则")
            wait_for(
                lambda: eval_js(settings, """document.getElementById('ad-rules').value.includes('/ads/')
                    && !document.getElementById('ad-rules').value.includes('/sponsored-pixel')"""),
                "default list restored to editor",
            )
            assert request(page, "/sponsored-pixel") == (204, False), "reset rules are still a draft"
            click_label(settings, "关闭")
            wait_for(lambda: not find_owned(proc.pid, "设置"), "discard default rules draft")
            action(hwnd, AD_SETTINGS)
            settings = wait_for(lambda: panel(port, "scripts"), "settings reopened")
            click_label(settings, "外观设置")
            wait_for(
                lambda: eval_js(settings, """!document.getElementById('appearance-settings').hidden
                    && document.getElementById('dark-theme').checked"""),
                "appearance settings shows dark theme",
            )
            eval_js(settings, "document.getElementById('dark-theme').checked=false")
            click_label(settings, "应用")
            wait_for(lambda: not dark_mode(settings), "settings uses light theme")
            capture(output, settings, "appearance-light")
            wait_theme(hwnd, page, False)
            action(hwnd, THEME)
            wait_theme(hwnd, page, True)
            action(hwnd, 3)
            assert proc.wait(timeout=15) == 0

            proc, port = start("fresh-webview", url, root)
            hwnd, page = open_page(proc, port, url)
            wait_theme(hwnd, page, True)
            assert request(page, "/sponsored-pixel") == (204, False)
            assert request(page, "/ads/approved") == (200, True)
            assert request(page, "/ads/blocked") == (204, False)
            print("Ads: disabled by default, blocked on the network, allow priority, defaults, toggle and restart")
            print("Theme: native toolbar, webpage and settings switch, dark theme restored after restart")
        finally:
            if proc is not None:
                stop(proc)
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    check(args.exe.resolve(), args.output.resolve())
