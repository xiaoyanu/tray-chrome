"""Exercise Basic Auth with isolated state and fresh WebView2 profiles on Windows."""

import argparse
from base64 import b64encode
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time

from desktop_check import (
    C, W, center, class_name, collect_windows, find_main, foreground, get_style, lift, mouse_event,
    native_text, press, send_message, set_cursor, set_text, stop, text, visible, wait_for, window_pid,
)


def auth_dialog(pid):
    for hwnd in collect_windows():
        owner = W.DWORD()
        window_pid(hwnd, C.byref(owner))
        if owner.value == pid and visible(hwnd) and text(hwnd) == "登录":
            return hwnd
    return None


def submit(dialog, password, *, prefilled=False):
    edits = [child for child in collect_windows(dialog) if text(child, class_name) == "Edit"]
    assert len(edits) == 2 and get_style(edits[1], -16) & 0x20, "expected a masked password field"
    remember = next(
        (child for child in collect_windows(dialog) if "记住此站点" in text(child)), None
    )
    assert remember and send_message(remember, 0xF0, 0, 0) == 1, "remember checkbox is checked"
    if prefilled:
        assert native_text(edits[0]) == "fixture-user"
        assert any("登录失败" in text(child) for child in collect_windows(dialog))
    else:
        set_text(edits[0], "fixture-user")
    set_text(edits[1], password)
    send_message(dialog, 0x111, 1, 0)  # WM_COMMAND, IDOK


def check(exe):
    requests = []
    expected = "test-password-first"

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path != "/protected":
                self.send_error(404)
                return
            supplied = self.headers.get("Authorization")
            correct = "Basic " + b64encode(f"fixture-user:{expected}".encode()).decode()
            result = "accepted" if supplied == correct else "incorrect" if supplied else "challenge"
            requests.append(result)
            if result == "accepted":
                self.send_response(200)
                self.send_header("Content-Type", "text/plain")
                self.end_headers()
                self.wfile.write(b"Authenticated")
            else:
                self.send_response(401)
                self.send_header("WWW-Authenticate", 'Basic realm="TrayChrome fixture"')
                self.end_headers()

    with (
        tempfile.TemporaryDirectory(prefix="traychrome-basic-auth-", ignore_cleanup_errors=True) as directory,
        ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server,
    ):
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        temporary = Path(directory)
        data_dir = temporary / "state"
        origin = f"http://127.0.0.1:{server.server_port}"
        secrets_file = data_dir / "basic-auth.json"

        def start(profile):
            env = dict(os.environ, WEBVIEW2_USER_DATA_FOLDER=str(temporary / profile),
                       TRAYCHROME_STATE_DIR=str(data_dir))
            return subprocess.Popen([str(exe), "--url", origin + "/protected",
                                     "--no-instance-hotkey"], cwd=exe.parent, env=env)

        try:
            proc = start("first-profile")
            try:
                dialog = wait_for(lambda: auth_dialog(proc.pid), "Basic Auth dialog")
                submit(dialog, expected)
                wait_for(lambda: "accepted" in requests, "first login")
                assert not auth_dialog(proc.pid)
                saved = secrets_file.read_bytes()
                entries = json.loads(saved)
                assert entries[0]["Origin"] == origin and entries[0]["UserName"] == "fixture-user"
                assert entries[0]["Password"] and expected.encode() not in saved
            finally:
                stop(proc)

            requests.clear()
            proc = start("second-profile")
            try:
                wait_for(lambda: "accepted" in requests, "automatic login in fresh profile")
                assert not auth_dialog(proc.pid)
            finally:
                stop(proc)

            requests.clear()
            expected = "test-password-second"
            proc = start("third-profile")
            try:
                dialog = wait_for(lambda: auth_dialog(proc.pid), "expired saved credential dialog")
                assert "incorrect" in requests
                submit(dialog, expected, prefilled=True)
                wait_for(lambda: "accepted" in requests, "login with replacement password")
                replaced = secrets_file.read_bytes()
                assert replaced != saved and expected.encode() not in replaced

                hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype"), "authenticated window")
                wait_for(lambda: not auth_dialog(proc.pid), "login dialog closed")
                lift(hwnd, -1)
                foreground(hwnd)
                set_cursor(*center(hwnd))
                mouse_event(0x08, 0, 0, 0, 0)  # Right button down.
                mouse_event(0x10, 0, 0, 0, 0)
                time.sleep(0.6)
                press(0x24)  # Clean mode is first.
                press(0x28)  # Move past the separator to Tray Chrome options.
                press(0x27)  # Open its submenu.
                time.sleep(0.45)
                press(0x23)  # The last item forgets this site's login.
                press(0x0D)
                wait_for(lambda: json.loads(secrets_file.read_bytes()) == [], "saved login removed from the context menu")
            finally:
                stop(proc)

            proc = start("forgotten-profile")
            try:
                wait_for(lambda: auth_dialog(proc.pid), "new prompt after forgetting saved login")
            finally:
                stop(proc)
        finally:
            server.shutdown()
            thread.join()
    print("Basic Auth dialog, DPAPI storage, login in a fresh profile, rejected-password retry, and context-menu forget OK")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    check(parser.parse_args().exe.resolve())
