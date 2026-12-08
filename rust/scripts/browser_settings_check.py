"""Check mobile emulation, site zoom and proxy restart in a real WebView2 instance."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit

from desktop_check import (
    bounds, center, click, drag, find_main, foreground, lift,
    press, send_message, stop, visible, wait_for,
)
from library_check import ACTION, ChromeUI, ask, capture, click_label, devtools, eval_js, fill_control, panel, set_checked
from window_parity_check import open_tray

PAGE = b"""<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Display fixture</title><style>body{min-height:140vh;background:#eaeffc}</style>
<button>Touch fixture</button><script>
window.input = [];
for (const event of ["touchstart","touchmove","touchend","pointerdown"])
  addEventListener(event, e => input.push([event, e.pointerType || "touch"]));
</script>"""


def check(exe, output):
    output.mkdir(parents=True, exist_ok=True)
    with socket.socket() as port_socket:
        port_socket.bind(("127.0.0.1", 0))
        port = port_socket.getsockname()[1]
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            requests.append((self.requestline, self.headers.get("User-Agent", "")))
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(PAGE)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(PAGE)

        def do_CONNECT(self):
            requests.append((self.requestline, self.headers.get("User-Agent", "")))
            self.send_error(502)

    temp = Path(tempfile.mkdtemp(prefix="traychrome-display-"))
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        base = f"http://127.0.0.1:{server.server_port}"
        env = dict(os.environ, WEBVIEW2_USER_DATA_FOLDER=str(temp / "webview"),
                   TRAYCHROME_STATE_DIR=str(temp / "state"), TRAYCHROME_DESKTOP_TEST_PORT=str(port))

        def target(url):
            return next((item for item in devtools(port) if item["url"] == url), None)

        def current(url):
            return wait_for(lambda: target(url), f"WebView {url}", 24)

        def display(view):
            return eval_js(view, """({
              mobile:navigator.userAgent.includes('iPhone'), touch:navigator.maxTouchPoints,
              coarse:matchMedia('(pointer:coarse)').matches,
              viewport:innerWidth, zoom:Number(getComputedStyle(document.documentElement).zoom),
              dpr:devicePixelRatio
            })""")

        def loaded(url, predicate):
            view = current(url)
            last = None
            def ready():
                nonlocal last
                try:
                    last = display(view)
                    return predicate(last)
                except AssertionError:
                    return False
            try:
                wait_for(ready, f"display of {url}")
            except AssertionError as error:
                raise AssertionError(f"{error}; last observation {last}") from error
            return view

        def action(hwnd, id):
            send_message(hwnd, ACTION, id, 0)

        def open_settings(hwnd):
            action(hwnd, 26)
            settings = wait_for(lambda: panel(port, "scripts"), "settings")
            click_label(settings, "浏览器设置")
            wait_for(lambda: eval_js(settings, "!document.getElementById('browser-settings').hidden"), "browser settings tab")
            return settings

        proc = subprocess.Popen(
            [str(exe), "--url", base + "/first", "--tab", base + "/same",
             "--tab", base.replace("127.0.0.1", "localhost") + "/other",
             "--size", "500x600", "--position", "75,75",
             "--instance-hotkey", "Ctrl+Alt+Shift+F9", "--lock-hotkey", "Ctrl+Alt+Shift+F10"],
            env=env, cwd=exe.parent,
        )
        try:
            hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype"), "main window")
            other_url = base.replace("127.0.0.1", "localhost") + "/other"
            current(base + "/same")
            current(other_url)
            first = loaded(base + "/first", lambda d: d["mobile"] and d["touch"] == 1 and d["zoom"] == 0.8)
            assert any("/first " in line and "iPhone" in ua for line, ua in requests)
            assert display(first)["viewport"] < 600
            x, y = center(hwnd)
            for _ in range(3):
                lift(hwnd, -2)
                lift(hwnd, -1)
                foreground(hwnd)
                time.sleep(0.1)
                drag((x, y), (x, y + 110))
                if eval_js(first, "input.some(([type]) => type === 'touchmove')"):
                    break
            else:
                raise AssertionError(f"mouse drag generates touchmove; got {eval_js(first, 'input')}, {bounds(hwnd)}")
            assert eval_js(first, "input.some(([type, pointer]) => type === 'pointerdown' && pointer === 'touch')")
            print("Mobile: iPhone request UA, live viewport and real mouse-to-touch drag", flush=True)

            ui = ChromeUI(port, hwnd)
            ui.more("zoom")
            wait_for(lambda: ui.shown("#zoom-input"), "zoom editor")
            ui.fill("#zoom-input", "125.5%")
            press(0x0D)
            same = loaded(base + "/same", lambda d: d["zoom"] == 1.255)
            other = loaded(other_url, lambda d: d["zoom"] == 0.8)
            first = loaded(base + "/first", lambda d: d["zoom"] == 1.255)
            action(hwnd, 32)
            wait_for(lambda: ui.shown("#zoom-input") and ui.value("#zoom-input") == "125.5", "updated zoom editor")
            capture(output, first, "mobile-page")
            press(0x1B)
            action(hwnd, 31)
            desktop = loaded(base + "/first", lambda d: not d["mobile"] and not d["coarse"] and d["zoom"] == 1)
            desktop_dpr = display(desktop)["dpr"]
            action(hwnd, 12)
            loaded(base + "/same", lambda d: not d["mobile"] and d["dpr"] == desktop_dpr)
            action(hwnd, 12)
            loaded(other_url, lambda d: not d["mobile"] and d["dpr"] < desktop_dpr)
            action(hwnd, 12)
            wait_for(lambda: any("/first " in line and "Windows" in ua for line, ua in requests), "desktop UA reaches origin")
            click((225, 230))
            wait_for(lambda: eval_js(desktop, "input.some(([type, pointer]) => type === 'pointerdown' && pointer === 'mouse')"), "desktop mouse input")
            print("Zoom: fractional input, same-host propagation, other-host default, native desktop zoom", flush=True)

            eval_js(desktop, "localStorage.displayCheck='same-profile'")
            tray = open_tray(proc.pid, hwnd, ui)
            press(0x1B)
            wait_for(lambda: not visible(tray), "dismiss tray before proxy restart")
            settings = open_settings(hwnd)
            capture(output, settings, "browser-settings")
            fill_control(settings, "#default-zoom", "90")
            fill_control(settings, "#current-zoom", "150")
            set_checked(settings, "#proxy-enabled", True)
            fill_control(settings, "#proxy-address", f"127.0.0.1:{server.server_port}")
            click_label(settings, "应用")
            wait_for(lambda: ask(settings, "browser_get")["pending"], "proxy settings saved")
            assert ask(settings, "browser_get")["currentZoom"] == "150", "应用 saves the current website zoom"
            browser_id = desktop["id"]
            toolbar_id = ui.target["id"]
            click_label(settings, "重启实例（使代理生效）")
            wait_for(lambda: (view := target(base + "/first")) and view["id"] != browser_id, "same-profile restart", 28)
            ui = ChromeUI(port, hwnd)
            assert ui.target["id"] != toolbar_id, "toolbar shares the restarted browser process"
            restarted = loaded(base + "/first", lambda d: not d["mobile"] and d["dpr"] > 1.1)
            assert eval_js(restarted, "localStorage.displayCheck") == "same-profile"
            assert current(base + "/same") and current(other_url)
            assert eval_js(restarted, "document.visibilityState") == "visible"
            saved = ask(open_settings(hwnd), "browser_get")
            assert not saved["pending"] and saved["currentZoom"] == "150" and saved["zoom"] == "90"
            tray = open_tray(proc.pid, hwnd, ui)
            press(0x1B)
            wait_for(lambda: not visible(tray), "tray recreated after proxy restart")

            proxy_url = "http://traychrome-display-check.test:8080/via-proxy"
            eval_js(restarted, f"setTimeout(() => location.href={proxy_url!r}, 0); true")
            proxied = current(proxy_url)
            try:
                wait_for(lambda: any(urlsplit(line.split()[1]).hostname == "traychrome-display-check.test"
                                     for line, _ in requests), "proxy receives absolute-form URL")
            except AssertionError as error:
                raise AssertionError(f"{error}; server observed {requests}; page {eval_js(proxied, 'document.title')}") from error
            assert eval_js(proxied, "document.title") == "Display fixture"
            assert any(line.startswith("GET /first ") for line, _ in requests)

            settings = open_settings(hwnd)
            action(hwnd, 37)
            assert ask(settings, "browser_get")["pending"]
            action(hwnd, 38)
            wait_for(lambda: (view := target(proxy_url)) and view["id"] != proxied["id"], "disable proxy restart", 28)
            settings = open_settings(hwnd)
            assert not ask(settings, "browser_get")["enabled"] and not ask(settings, "browser_get")["pending"]
            assert sum("/via-proxy " in line for line, _ in requests) == 1
            print("Proxy: real HTTP request while enabled, loopback bypass, disable restart, tabs and profile retained", flush=True)
        finally:
            stop(proc)
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    check(args.exe.resolve(), args.output.resolve())
