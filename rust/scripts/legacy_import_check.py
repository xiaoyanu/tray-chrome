"""Migrate an isolated C# installation and start the resulting Rust profile."""
import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile

from desktop_check import C, W, USER, collect_windows, find_main, press, signature, stop, text, visible, wait_for, window_pid
from benchmark import children
from library_check import ACTION, devtools, eval_js
from parity_check import serving
from http.server import BaseHTTPRequestHandler


post_message = signature(USER, "PostMessageW", W.BOOL, W.HWND, W.UINT, W.WPARAM, W.LPARAM)


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        body = b"<title>Migration cookie fixture</title><p>Migration</p>"
        self.send_response(200)
        if self.path == "/login":
            body += b"<script>localStorage.migrated = 'yes'; fetch('/login-ready')</script>"
            self.send_header("Set-Cookie", "migration=kept; Max-Age=3600; Path=/; HttpOnly")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        if self.path == '/login-ready':
            self.server.login_ready = self.headers.get('Cookie', '')
        if self.path == '/check':
            self.server.migrated_cookie = self.headers.get('Cookie', '')


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8-sig")


def debug_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def page_at(port, url):
    return next((page for page in devtools(port) if page["url"] == url), None)


def csharp_profile(executable, root, site, web):
    copied = root / "webview-source" / "TrayChrome.exe"
    copied.parent.mkdir()
    shutil.copyfile(executable, copied)
    profile = copied.with_suffix(".exe.WebView2")
    env = dict(os.environ, WEBVIEW2_USER_DATA_FOLDER=str(profile))
    process = subprocess.Popen(
        [str(copied), "--open", "--url", site + "login", "--instance-hotkey", "Ctrl+Alt+Shift+F8"],
        cwd=copied.parent, env=env,
    )
    try:
        try:
            wait_for(lambda: "migration=kept" in getattr(web, "login_ready", ""),
                     "old WebView2 gets the login cookie and reports storage ready", 25)
        except AssertionError as error:
            captions = []
            for window in collect_windows():
                owner = W.DWORD()
                window_pid(window, C.byref(owner))
                if owner.value == process.pid and visible(window):
                    captions.append(text(window))
            raise AssertionError(
                f"{error}; exit={process.poll()}, profile={profile.exists()}, windows={captions}"
            ) from error
        pipe_path = rf"\\.\pipe\TrayChrome.Instance.{process.pid}"
        with open(pipe_path, "r+b", buffering=0) as pipe:
            pipe.write(b"close\n")
            assert not json.loads(pipe.readline())["Error"]
        assert process.wait(timeout=15) == 0
    finally:
        stop(process)
        wait_for(lambda: not children(process.pid), "old WebView2 processes exit")
    return profile


def check(exe, csharp=None):
    with tempfile.TemporaryDirectory(prefix="traychrome-legacy-") as temp, serving(Site) as web:
        root = Path(temp)
        source = root / "旧版"
        installed = root / "便携版" / exe.name
        installed.parent.mkdir()
        shutil.copy2(exe, installed)
        destination = installed.with_name("data")
        env = {key: value for key, value in os.environ.items()
               if key not in ("TRAYCHROME_STATE_DIR", "WEBVIEW2_USER_DATA_FOLDER")}
        env["LOCALAPPDATA"] = str(root / "旧版 AppData")
        site = f"http://127.0.0.1:{web.server_port}/"
        check_url = site + 'check'
        write(source / "settings.json", {
            "HomePage": check_url, "IsDarkMode": True, "ZoomFactor": 0.9, "WindowOpacity": 0.61,
            "WindowWidth": 380, "WindowHeight": 440, "WindowLeft": 80, "WindowTop": 85,
            "IsTopMost": False, "EnableGlobalHotKey": True, "Hotkey": "ctrl + alt + x",
            "WindowLockHotkey": "", "IsMobileUA": False, "ProxyServer": "old-proxy-without-port",
        })
        write(source / "site-zoom.json", {"127.0.0.1": 1.25, "::1": 1.1, "traychrome.invalid": 0.95})
        write(source / "Bookmarks.chrome.json", {"version": 1, "roots": {
            "bookmark_bar": {"id": "1", "name": "书签栏", "type": "folder", "children": [
                {"id": "50", "name": "旧书签", "type": "url", "url": site}
            ]}
        }})
        (source / "userscripts" / "fixture.user.js").parent.mkdir()
        (source / "userscripts" / "fixture.user.js").write_text(
            "// ==UserScript==\n// @name Fixture\n// @match http://127.0.0.1/*\n// ==/UserScript==\n"
            "document.body.dataset.importedScript = 'ran';\n", encoding="utf-8")
        write(source / "userscripts" / ".state.json", {"Disabled": ["fixture.user.js"]})
        write(source / "userscripts" / ".values" / "fixture.user.js.json", {"sample": [1, 2]})
        group = root / "外部 App 组.json"
        write(group, {"Name": "工作", "Apps": [{"Url": site}]})
        write(source / "app-groups.json", {"Files": [str(group)], "ActiveFile": str(group)})
        originals = {file: file.read_bytes() for file in source.rglob("*") if file.is_file()}
        command = [str(installed), "--import-csharp", str(source)]
        if csharp:
            command += ["--import-webview2", str(csharp_profile(csharp, root, site, web))]
        status = subprocess.run(command, cwd=root, env=env, capture_output=True, encoding='utf-8', timeout=25)
        assert status.returncode == 0, (status.returncode, status.stderr)
        prefs = json.loads((destination / "browser-settings.json").read_text(encoding="utf-8"))
        assert prefs["dark_theme"] and prefs["opacity"] == 61 and prefs["default_zoom"] == 0.9, prefs
        assert prefs["site_zooms"] == {"127.0.0.1": 1.25, "[::1]": 1.1, "traychrome.invalid": 0.95}
        assert not prefs["proxy"]["enabled"]
        assert prefs["lock_hotkey"] == ""
        selection = json.loads((destination / "app-group-selection.json").read_text(encoding="utf-8"))
        saved_group = json.loads((destination / "app-groups" / selection).read_text(encoding="utf-8"))
        assert saved_group["Name"] == "工作" and saved_group["Apps"][0]["Url"] == site
        assert all(file.read_bytes() == data for file, data in originals.items())
        assert (source / "userscripts" / ".values" / "fixture.user.js.json").read_bytes() == (
            destination / "userscripts" / ".values" / "fixture.user.js.json").read_bytes()
        port = debug_port()
        env["TRAYCHROME_DESKTOP_TEST_PORT"] = str(port)
        proc = subprocess.Popen([str(installed), "--instance-hotkey", "Ctrl+Alt+Shift+F9"], env=env, cwd=root)
        hwnd = None
        try:
            hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype", shown=False),
                            "main window stays hidden after ordinary launch")
            page = wait_for(lambda: page_at(port, check_url), "restored homepage", 25)
            assert (destination / "WebView2" / "EBWebView" / "Local State").is_file()
            assert list((destination / "logs").glob(f"TrayChrome-*-{proc.pid}.log"))
            assert not (Path(env["LOCALAPPDATA"]) / "TrayChromeRustPrototype").exists()
            assert not visible(hwnd)
            assert eval_js(page, "document.body.dataset.importedScript") is None
            if csharp:
                assert eval_js(page, "localStorage.migrated") == "yes"
                assert "migration=kept" in web.migrated_cookie, "C# HttpOnly cookie reached the server"
                print("C# WebView2 HttpOnly cookie and localStorage reached the Rust instance")
            press(0x11, 0x12, 0x10, 0x78)
            wait_for(lambda: visible(hwnd), "boss key shows the migrated window")
            assert visible(hwnd)
        finally:
            try:
                if hwnd and proc.poll() is None:
                    assert post_message(hwnd, ACTION, 3, 0)
                    try:
                        proc.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        if proc.poll() is None and visible(hwnd):
                            assert post_message(hwnd, ACTION, 3, 0)
                        proc.wait(timeout=10)
            finally:
                stop(proc)
                wait_for(lambda: not children(proc.pid), "migrated WebView2 processes exit")
        print("C# settings, external App group, script state and source preservation verified")
        print("Regular startup uses data beside the EXE from a different working directory and the boss key restores the window")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument('--csharp', type=Path, help='C# self-contained single-file build')
    options = parser.parse_args()
    check(options.exe.resolve(), options.csharp.resolve() if options.csharp else None)
