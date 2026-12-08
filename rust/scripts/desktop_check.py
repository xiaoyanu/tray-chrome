import argparse
import ctypes as C
from ctypes import wintypes as W
import io
import json
import os
import socket
from pathlib import Path
import struct
import subprocess
import tempfile
import threading
import time
import tkinter as tk
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse

USER = C.WinDLL("user32", use_last_error=True)
GDI = C.WinDLL("gdi32", use_last_error=True)
KERNEL = C.WinDLL("kernel32", use_last_error=True)
PSAPI = C.WinDLL("psapi", use_last_error=True)
USER.SetProcessDPIAware()
ENUM_PROC = C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)


def signature(dll, name, restype, *args):
    call = getattr(dll, name)
    call.restype, call.argtypes = restype, args
    return call


enum_windows = signature(USER, "EnumWindows", W.BOOL, ENUM_PROC, W.LPARAM)
enum_children = signature(USER, "EnumChildWindows", W.BOOL, W.HWND, ENUM_PROC, W.LPARAM)
window_pid = signature(USER, "GetWindowThreadProcessId", W.DWORD, W.HWND, C.POINTER(W.DWORD))
window_rect = signature(USER, "GetWindowRect", W.BOOL, W.HWND, C.POINTER(W.RECT))
window_text = signature(USER, "GetWindowTextW", C.c_int, W.HWND, W.LPWSTR, C.c_int)
class_name = signature(USER, "GetClassNameW", C.c_int, W.HWND, W.LPWSTR, C.c_int)
visible = signature(USER, "IsWindowVisible", W.BOOL, W.HWND)
foreground = signature(USER, "SetForegroundWindow", W.BOOL, W.HWND)
get_cursor = signature(USER, "GetCursorPos", W.BOOL, C.POINTER(W.POINT))
get_metrics = signature(USER, "GetSystemMetrics", C.c_int, C.c_int)
set_cursor = signature(USER, "SetCursorPos", W.BOOL, C.c_int, C.c_int)
get_dc = signature(USER, "GetDC", W.HDC, W.HWND)
release_dc = signature(USER, "ReleaseDC", C.c_int, W.HWND, W.HDC)
get_pixel = signature(GDI, "GetPixel", W.DWORD, W.HDC, C.c_int, C.c_int)
create_dc = signature(GDI, "CreateCompatibleDC", W.HDC, W.HDC)
create_bitmap = signature(GDI, "CreateCompatibleBitmap", W.HBITMAP, W.HDC, C.c_int, C.c_int)
select_object = signature(GDI, "SelectObject", W.HANDLE, W.HDC, W.HANDLE)
copy_pixels = signature(GDI, "BitBlt", W.BOOL, W.HDC, C.c_int, C.c_int, C.c_int, C.c_int,
                        W.HDC, C.c_int, C.c_int, W.DWORD)
delete_bitmap = signature(GDI, "DeleteObject", W.BOOL, W.HANDLE)
delete_dc = signature(GDI, "DeleteDC", W.BOOL, W.HDC)
get_style = signature(USER, "GetWindowLongW", W.LONG, W.HWND, C.c_int)
open_input_desktop = signature(USER, "OpenInputDesktop", W.HANDLE, W.DWORD, W.BOOL, W.DWORD)
close_desktop = signature(USER, "CloseDesktop", W.BOOL, W.HANDLE)
layer = signature(USER, "GetLayeredWindowAttributes", W.BOOL, W.HWND, C.POINTER(W.DWORD), C.POINTER(W.BYTE), C.POINTER(W.DWORD))
send_message = signature(USER, "SendMessageW", W.LPARAM, W.HWND, W.UINT, W.WPARAM, W.LPARAM)
ancestor = signature(USER, "GetAncestor", W.HWND, W.HWND, W.UINT)
window_order = signature(USER, "SetWindowPos", W.BOOL, W.HWND, W.HWND, C.c_int, C.c_int, C.c_int, C.c_int, W.UINT)
double_click_ms = signature(USER, "GetDoubleClickTime", W.UINT)
mouse_event = signature(USER, "mouse_event", None, W.DWORD, W.DWORD, W.DWORD, W.DWORD, W.WPARAM)
key_event = signature(USER, "keybd_event", None, W.BYTE, W.BYTE, W.DWORD, W.WPARAM)
scan_code = signature(USER, "MapVirtualKeyW", W.UINT, W.UINT, W.UINT)
system_parameters = signature(USER, "SystemParametersInfoW", W.BOOL, W.UINT, W.UINT, C.c_void_p, W.UINT)


def collect_windows(parent=None):
    windows = []
    @ENUM_PROC
    def visit(hwnd, _):
        windows.append(hwnd)
        return True
    if parent:
        enum_children(parent, visit, 0)
    else:
        enum_windows(visit, 0)
    return windows


def text(hwnd, getter=window_text):
    buffer = C.create_unicode_buffer(512)
    getter(hwnd, buffer, len(buffer))
    return buffer.value


def bounds(hwnd):
    result = W.RECT()
    assert window_rect(hwnd, C.byref(result))
    return result.left, result.top, result.right, result.bottom


def rgb(point):
    dc = get_dc(None)
    try:
        return pixel_rgb(dc, point)
    finally:
        release_dc(None, dc)


def pixel_rgb(dc, point):
    packed = get_pixel(dc, *point)
    return tuple((packed >> shift) & 255 for shift in (0, 8, 16))


def press(*keys):
    for key in keys:
        key_event(key, scan_code(key, 0), int(key in (0x25, 0x27)), 0)
    time.sleep(0.04)
    for key in reversed(keys):
        key_event(key, scan_code(key, 0), 2 | int(key in (0x25, 0x27)), 0)


def sample_fade(hwnd, points, foreground_colors, backdrop):
    def alpha(pixel, color):
        contrast = [front - back for front, back in zip(color, backdrop)]
        return sum((value - back) * delta for value, back, delta in zip(pixel, backdrop, contrast)) / sum(
            delta * delta for delta in contrast
        )

    stationary = bounds(hwnd)
    xs, ys = zip(*points)
    left, top = min(xs), min(ys)
    width, height = max(xs) - left + 1, max(ys) - top + 1
    screen = get_dc(None)
    buffer = create_dc(screen)
    bitmap = create_bitmap(screen, width, height)
    old_bitmap = select_object(buffer, bitmap)
    shortcut = threading.Thread(target=press, args=(0x11, 0x12, 0x10, 0x78))
    samples = []
    deadline = time.perf_counter() + 0.35
    shortcut.start()
    try:
        while time.perf_counter() < deadline:
            assert copy_pixels(buffer, 0, 0, width, height, screen, left, top, 0x40CC0020)
            sample = tuple(round(alpha(pixel_rgb(buffer, (x - left, y - top)), color), 2)
                           for (x, y), color in zip(points, foreground_colors))
            if not samples or sample != samples[-1]:
                samples.append(sample)
            assert bounds(hwnd) == stationary, "window moved during the fade"
            time.sleep(0.005)
    finally:
        shortcut.join()
        select_object(buffer, old_bitmap)
        delete_bitmap(bitmap)
        delete_dc(buffer)
        release_dc(None, screen)
    return samples


def check_fade(samples, showing):
    assert all(-0.03 <= page <= 0.54 and -0.03 <= toolbar <= 0.54 for page, toolbar in samples), samples
    assert all(abs(page - toolbar) <= 0.06 for page, toolbar in samples), samples
    intermediate = {page for page, toolbar in samples if 0.04 < page < 0.46 and 0.04 < toolbar < 0.46}
    assert len(intermediate) >= 2, f"missing intermediate fade frames: {samples}"
    assert all((next_page - page) * (1 if showing else -1) >= -0.04
               for (page, _), (next_page, _) in zip(samples, samples[1:])), samples


def move_pointer(point):
    # Send a move through WH_MOUSE_LL before injecting any button input.
    left, top = get_metrics(76), get_metrics(77)  # Virtual screen origin.
    width, height = get_metrics(78), get_metrics(79)
    x = ((point[0] - left) * 65536 + width - 1) // width
    y = ((point[1] - top) * 65536 + height - 1) // height
    mouse_event(0xC001, x, y, 0, 0)  # Move, absolute coordinates, virtual screen.


def click(point, middle=False):
    move_pointer(point)
    down, up = (0x20, 0x40) if middle else (2, 4)
    mouse_event(down, 0, 0, 0, 0)
    time.sleep(0.04)
    mouse_event(up, 0, 0, 0, 0)


def drag(origin, target):
    move_pointer(origin)
    mouse_event(2, 0, 0, 0, 0)
    time.sleep(0.1)
    for step in range(1, 11):
        move_pointer(tuple(a + (b - a) * step // 10 for a, b in zip(origin, target)))
        time.sleep(0.035)
    mouse_event(4, 0, 0, 0, 0)


def wait_for(predicate, label, timeout=12, pump=lambda: None):
    deadline = time.perf_counter() + timeout
    while time.perf_counter() < deadline:
        pump()
        result = predicate()
        if result:
            return result
        time.sleep(0.015)
    raise AssertionError(f"Timed out: {label}")


PAGE = """<!doctype html><meta charset="utf-8"><title>Browser fixture</title>
<style>html{background:rgb(204,48,60);color:white;font:18px sans-serif}
body{margin:16px}a{color:white} audio{display:none}</style>
<a href="{base}/second">Page two</a> <a href="{base}/popup" target="_blank">Open tab</a>
<input aria-label="Test input"><audio loop src="/tone.wav"></audio>
<script>
const page = location.pathname.slice(1) || "home";
const signal = kind => fetch("/signal/" + kind + "/" + page, {{cache:"no-store"}});
const audio = document.querySelector("audio");
addEventListener("load", () => {{
  signal("loaded");
  requestAnimationFrame(() => requestAnimationFrame(() => signal("ready")));
}});
addEventListener("click", () => {{ signal("click"); if (audio.paused) audio.play().catch(() => {{}}); }});
addEventListener("keydown", e => {{ if(e.key.toLowerCase() === "k") signal("key"); }});
audio.addEventListener("playing", () => signal("playing"));
audio.addEventListener("pause", () => signal("pause"));
</script>""".replace("{background:", "{{background:").replace("sans-serif}", "sans-serif}}").replace("body{margin:16px}", "body{{margin:16px}}").replace("a{color:white}", "a{{color:white}}").replace("audio{display:none}", "audio{{display:none}}")


class Fixture:
    def __init__(self):
        self.events = {}
        audio = io.BytesIO()
        with wave.open(audio, "wb") as track:
            track.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
            track.writeframes((struct.pack("<16h", *([120] * 8 + [-120] * 8))) * 500)

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                path = urlparse(self.path).path
                if path.startswith("/signal/"):
                    self.server.fixture.events.setdefault(path, []).append(time.perf_counter())
                    body, content = b"OK", "text/plain"
                elif path == "/tone.wav":
                    body, content = audio.getvalue(), "audio/wav"
                else:
                    body = PAGE.format(base=self.server.fixture.url).encode()
                    content = "text/html; charset=utf-8"
                self.send_response(200)
                self.send_header("Content-Type", content)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.fixture = self
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def close(self):
        self.server.shutdown()
        self.thread.join()
        self.server.server_close()

    def seen(self, kind, page, count=1):
        values = self.events.get(f"/signal/{kind}/{page}", [])
        return values[count - 1] if len(values) >= count else None


def launch(exe, profile, url, *, size="900x650", origin=None, tabs=(), switches=(), debug_port=None):
    env = os.environ.copy()
    env["WEBVIEW2_USER_DATA_FOLDER"] = str(profile)
    env["TRAYCHROME_STATE_DIR"] = str(profile.parent / f"{profile.name}-state")
    if debug_port:
        env["TRAYCHROME_DESKTOP_TEST_PORT"] = str(debug_port)
    args = [str(exe), "--open", "--size", size]
    if url:
        args.extend(["--url", url])
    for target in tabs:
        args.extend(["--tab", target])
    if origin is not None:
        args.extend(["--position", f"{origin[0]},{origin[1]}"])
    return subprocess.Popen(args + list(switches), cwd=exe.parent, env=env)


def find_main(pid, class_filter=None, shown=True):
    for hwnd in collect_windows():
        owner = W.DWORD()
        window_pid(hwnd, C.byref(owner))
        if owner.value == pid and (not shown or visible(hwnd)):
            if get_style(hwnd, -20) & 0x08000000:  # Exclude the C# shadow window (WS_EX_NOACTIVATE).
                continue
            if class_filter and text(hwnd, class_name) != class_filter:
                continue
            left, top, right, bottom = bounds(hwnd)
            if right - left >= 200 and bottom - top >= 150:
                return hwnd
    return None


def native_text(hwnd):
    buffer = C.create_unicode_buffer(2048)
    send_message(hwnd, 0xD, len(buffer), C.addressof(buffer))
    return buffer.value


def set_text(hwnd, value):
    buffer = C.create_unicode_buffer(value)
    send_message(hwnd, 0xC, 0, C.addressof(buffer))


def element(parent, caption):
    for child in collect_windows(parent):
        if text(child) == caption:
            return child
    return None


def center(hwnd):
    left, top, right, bottom = bounds(hwnd)
    return (left + right) // 2, (top + bottom) // 2


def lift(hwnd, after=None):
    if not window_order(hwnd, after, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010):
        raise C.WinError(C.get_last_error())


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
    proc.wait(timeout=10)


def smoke(exe, root):
    from library_check import ChromeUI

    desktop = open_input_desktop(0, False, 0x0001)
    if not desktop:
        raise RuntimeError("The desktop test requires access to the unlocked Windows desktop.")
    close_desktop(desktop)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    cursor = W.POINT()
    get_cursor(C.byref(cursor))
    fixture = Fixture()
    test_shortcuts = ("--instance-hotkey", "Ctrl+Alt+Shift+F9", "--lock-hotkey", "Ctrl+Alt+Shift+F10")
    backdrop = tk.Tk()
    backdrop.title("Independent test backdrop")
    backdrop.geometry("900x740+50+50")
    canvas = tk.Canvas(backdrop, background="#1c64b9", highlightthickness=0)
    canvas.pack(fill="both", expand=True)
    received = []
    canvas.bind("<Button-1>", lambda event: received.append((event.x_root, event.y_root)))
    right_clicks = []
    motions = []
    canvas.bind("<Button-3>", lambda event: right_clicks.append((event.x_root, event.y_root)))
    canvas.bind("<B1-Motion>", lambda event: motions.append((event.x_root, event.y_root)))
    try:
        backdrop.update()
        backdrop_hwnd = ancestor(backdrop.winfo_id(), 2)
        blue = (28, 100, 185)
        # Keep the two test windows above unrelated desktop windows during pixel checks.
        lift(backdrop_hwnd, -1)
        wait_for(lambda: rgb((510, 530)) == blue, "desktop test color visible", pump=backdrop.update)
        profile = Path(tempfile.mkdtemp(prefix="traychrome-smoke-profile-")) / "webview"
        state_dir = profile.parent / f"{profile.name}-state"
        state_dir.mkdir()
        (state_dir / "session.json").write_text(json.dumps({"tabs": [fixture.url]}), encoding="utf-8")
        proc = launch(exe, profile, None, size="540x480", origin=(160, 150), switches=test_shortcuts, debug_port=port)
        try:
            hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype"), "prototype window", pump=backdrop.update)
            lift(hwnd, -1)
            foreground(hwnd)
            wait_for(lambda: fixture.seen("ready", "home"), "fixture loaded", pump=backdrop.update)
            ui = ChromeUI(port, hwnd)
            lift(hwnd, -2)
            lift(hwnd, -1)
            left, top, right, bottom = ui.rect("#window-content")
            point = ((left + right) // 2, bottom - 170)
            full = wait_for(lambda: rgb(point) == (204, 48, 60) and rgb(point), "opaque webpage pixels", pump=backdrop.update)
            assert not ui.shown("#tabs"), "single-tab mode should hide the tab row"
            address, back = "#address", "#back"
            assert point[1] < ui.point(address)[1] < bottom
            assert point[1] < ui.point(back)[1] < bottom
            toolbar_point = (ui.rect("#address-form")[0] + 8, ui.rect("#address-form")[1] + 6)
            toolbar_full = rgb(toolbar_point)
            assert toolbar_full != blue and toolbar_full != full, toolbar_full
            theme = ui.eval("getComputedStyle(document.documentElement).getPropertyValue('--chrome').trim()")
            frame_color = tuple(bytes.fromhex(theme.removeprefix('#')))
            frame_points = [(left + 3, point[1]), (right - 4, point[1]), (point[0], top + 3)]
            frame_pixels = [rgb(p) for p in frame_points]
            assert frame_pixels == [frame_color] * len(frame_points), frame_pixels
            outer_left, _, _, outer_bottom = bounds(hwnd)
            assert left - outer_left > 24, "the shell needs room for the shadow"
            outer_pixels = [rgb((outer_left + 1, point[1])), rgb((point[0], outer_bottom - 2))]
            assert outer_pixels == [blue, blue], outer_pixels
            assert max(rgb((left - 12, point[1]))) < max(blue), "the shadow must be visible outside the content"
            assert all(raw <= color for raw, color in zip(rgb((left + 1, top + 1)), blue)), "the round corner must reveal the backdrop"
            assert ui.eval("""[document.documentElement, document.body, document.getElementById('root'),
                document.querySelector('.window-shell')].every(node => getComputedStyle(node).backgroundColor === 'rgba(0, 0, 0, 0)')""")
            ui.more("opacity")
            wait_for(lambda: ui.eval("document.activeElement.id === 'opacity-slider'"), "opacity slider opens", pump=backdrop.update)
            def window_alpha():
                alpha = W.BYTE()
                return alpha.value if layer(hwnd, None, C.byref(alpha), None) else -1

            for opacity in range(90, 49, -10):
                press(0x22)  # Page Down lowers the range input by ten.
                wait_for(lambda: window_alpha() == (opacity * 255 + 50) // 100,
                         f"{opacity}% window alpha", pump=backdrop.update)
                assert ui.eval("document.activeElement.id === 'opacity-slider'"), opacity

            def half_ready():
                return window_alpha() == 128
            wait_for(half_ready, "50% window alpha", pump=backdrop.update)
            press(0x1B)
            wait_for(lambda: not ui.shown("#sheet"), "Escape closes opacity slider", pump=backdrop.update)
            animation_enabled = W.BOOL()
            fades = {}
            if system_parameters(0x1042, 0, C.byref(animation_enabled), 0) and animation_enabled.value:
                for showing in (False, True):
                    label = "show" if showing else "hide"
                    fades[label] = sample_fade(hwnd, (point, toolbar_point), (full, toolbar_full), blue)
                    check_fade(fades[label], showing)
                wait_for(lambda: visible(hwnd) and half_ready(), "fade restores 50% opacity", pump=backdrop.update)
            ui.more("opacity")
            wait_for(lambda: ui.eval("document.activeElement.id === 'opacity-slider'"), "opacity slider reopens", pump=backdrop.update)
            press(0x24)
            wait_for(lambda: not visible(hwnd), "0% hides the window", pump=backdrop.update)
            press(0x11, 0x12, 0x10, 0x78)
            wait_for(lambda: visible(hwnd) and half_ready(), "0% restores pre-slider opacity", pump=backdrop.update)
            lift(hwnd, -1)
            half = wait_for(lambda: (p := rgb(point)) and all(abs(value - (front+back)/2) <= 8 for value, front, back in zip(p, full, blue)) and p, "webpage pixels blend with desktop", pump=backdrop.update)

            assert all(abs(value - (front+backdrop_color)/2) <= 8
                       for value, front, backdrop_color in zip(rgb(toolbar_point), toolbar_full, blue))
            click(point)
            wait_for(lambda: fixture.seen("click", "home"), "page receives click while unlocked", pump=backdrop.update)
            wait_for(lambda: fixture.seen("playing", "home"), "web audio playing", pump=backdrop.update)
            ui.click("#more")
            wait_for(lambda: ui.shown("#menu"), "more menu opens", pump=backdrop.update)
            press(0x11, 0x12, 0x10, 0x79)
            wait_for(lambda: get_style(hwnd, -20) & 0x20, "global click-through shortcut", pump=backdrop.update)
            wait_for(lambda: not ui.shown("#menu"), "locking dismisses open browser menu", pump=backdrop.update)
            desktop_before_lock_click = len(received)
            click(point)
            wait_for(lambda: received[desktop_before_lock_click:] == [point],
                     "click crosses webpage to another process", pump=backdrop.update)
            click_count = len(received)
            drag(point, (point[0] + 35, point[1] + 25))
            wait_for(lambda: motions and motions[-1][0] >= point[0] + 25,
                     "left drag crosses the locked webpage", pump=backdrop.update)
            assert len(received) == click_count + 1
            move_pointer(toolbar_point)
            mouse_event(0x08, 0, 0, 0, 0)
            mouse_event(0x10, 0, 0, 0, 0)
            wait_for(lambda: right_clicks == [toolbar_point],
                     "right click crosses the locked toolbar", pump=backdrop.update)
            assert not fixture.seen("click", "home", 2)
            press(0x11, 0x12, 0x10, 0x79)
            wait_for(lambda: not get_style(hwnd, -20) & 0x20, "unlock globally", pump=backdrop.update)
            lift(hwnd, -1)
            click(point)
            wait_for(lambda: fixture.seen("click", "home", 2), "web input restored", pump=backdrop.update)
            assert len(received) == click_count + 1, "unlocked click leaked to desktop"

            back_size = ui.rect(back)
            press(0x11, 0x12, 0x10, 0x78)
            wait_for(lambda: not visible(hwnd), "boss key hides browser", pump=backdrop.update)
            wait_for(lambda: fixture.seen("pause", "home"), "boss key pauses web audio", pump=backdrop.update)
            wait_for(lambda: rgb(point) == blue, "hidden window leaves desktop visible", pump=backdrop.update)
            press(0x11, 0x12, 0x10, 0x78)
            wait_for(lambda: visible(hwnd) and half_ready(), "boss key restores previous opacity", pump=backdrop.update)
            restored_size = ui.rect(back)
            assert restored_size == back_size, f"Back button moved after show: {back_size} -> {restored_size}"
            press(ord("K"))
            wait_for(lambda: fixture.seen("key", "home"), "boss key restores webpage keyboard focus", pump=backdrop.update)
            click(point)
            wait_for(lambda: fixture.seen("playing", "home", 2), "web audio can play again", pump=backdrop.update)

            press(0x11, 0x10, ord("B"))
            wait_for(lambda: not ui.shown(address) and not ui.shown(back), "Clean mode hides both toolbars", pump=backdrop.update)
            clean_left, _, _, _ = bounds(hwnd)
            grip = ui.point("#clean-grip")
            drag(grip, (grip[0] + 45, grip[1] + 24))
            wait_for(lambda: bounds(hwnd)[0] >= clean_left + 30, "Clean mode top edge moves window", pump=backdrop.update)
            press(0x11, ord("L"))
            wait_for(lambda: ui.shown(address) and ui.shown(back), "Ctrl+L restores chrome from Clean mode", pump=backdrop.update)
            wait_for(lambda: ui.eval("document.activeElement.id === 'address'"), "Ctrl+L focuses address")
            ui.fill(address, fixture.url + "/second")
            press(0x0D)
            wait_for(lambda: fixture.seen("ready", "second"), "Ctrl+L and Enter navigate", pump=backdrop.update)
            press(0x11, ord("T"))
            wait_for(lambda: ui.shown("#tabs"), "second tabs reveals the tab row", pump=backdrop.update)
            wait_for(lambda: ui.value(address) in ("", "about:blank"), "Ctrl+T opens a new tab", pump=backdrop.update)
            wait_for(lambda: ui.eval("document.activeElement.id === 'address'"), "Ctrl+T focuses address")
            assert ui.eval("document.getElementById('search-engine').tagName === 'BUTTON'")
            ui.click("#search-engine")
            wait_for(lambda: ui.shown("[role=listbox]"), "styled search options open")
            press(0x28)
            press(0x0D)
            wait_for(lambda: ui.eval("document.getElementById('search-engine').textContent.trim() === 'Bing'"),
                     "keyboard selection changes the engine")
            wait_for(lambda: not ui.shown("[role=listbox]"), "selection closes the search options")
            press(0x11, ord("L"))
            wait_for(lambda: ui.eval("document.activeElement.id === 'address'"), "address is reachable after the select closes")
            ui.fill(address, fixture.url + "/third")
            press(0x0D)
            wait_for(lambda: fixture.seen("ready", "third"), "new tab opens its own page", pump=backdrop.update)
            ids = lambda: ui.eval("[...document.querySelectorAll('.tab')].map(e => e.dataset.tab)")
            first, second = ids()
            tab = lambda id: f'[data-tab="{id}"] .tab-select'
            drag(ui.point(tab(second)), ui.point(tab(first)))
            wait_for(lambda: ids() == [second, first], "drag reorders tabs", pump=backdrop.update)
            drag(ui.point(tab(second)), ui.point(tab(first)))
            wait_for(lambda: ids() == [first, second], "drag moves tab back", pump=backdrop.update)
            press(0x11, 0x09)
            wait_for(lambda: ui.value(address).endswith("/second"), "Ctrl+Tab switches back", pump=backdrop.update)
            press(0x11, 0x10, 0x09)
            wait_for(lambda: ui.value(address).endswith("/third"), "Ctrl+Shift+Tab switches forward", pump=backdrop.update)
            press(0x11, ord("W"))
            wait_for(lambda: ui.value(address).endswith("/second"), "Ctrl+W closes current tab", pump=backdrop.update)
            wait_for(lambda: not ui.shown("#tabs"), "last tab hides the tab row again", pump=backdrop.update)
            assert not fixture.seen("ready", "second", 2), "tab switch must keep the original document"
            press(0x11, 0x10, ord("T"))
            wait_for(lambda: fixture.seen("ready", "third", 2), "Ctrl+Shift+T reopens the last closed tab", pump=backdrop.update)
            press(0x11, ord("W"))
            wait_for(lambda: ui.value(address).endswith("/second"), "return to original tab", pump=backdrop.update)
            press(0x12, 0x25)
            wait_for(lambda: ui.value(address).rstrip("/") == fixture.url, "Alt+Left navigates back", pump=backdrop.update)
            press(0x12, 0x27)
            wait_for(lambda: ui.value(address).endswith("/second"), "Alt+Right navigates forward", pump=backdrop.update)
            previous_reads = len(fixture.events.get("/signal/ready/second", []))
            press(0x11, ord("R"))
            wait_for(lambda: fixture.seen("ready", "second", previous_reads + 1), "Ctrl+R reloads", pump=backdrop.update)
            press(0x11, ord("T"))
            wait_for(lambda: ui.shown("#tabs"), "new tab row is visible")
            click(ui.point(".tab.active .tab-select"), middle=True)
            wait_for(lambda: ui.value(address).endswith("/second"), "middle-click closes a tab", pump=backdrop.update)
            press(0x11, 0x10, ord("T"))
            wait_for(lambda: fixture.seen("ready", "third", 3), "second tab is active before exit", pump=backdrop.update)
            ui.more("theme")
            wait_for(lambda: ui.eval("document.documentElement.classList.contains('dark')"), "dark toolbar")
            ui.more("address_position")
            wait_for(lambda: ui.point(address)[1] < center(hwnd)[1], "address can move to the top")
            saved_bounds = bounds(hwnd)
            # Route the exact command selected by Exit in the native tray menu.
            send_message(hwnd, 0x8002, 3, 0)
            assert proc.wait(timeout=10) == 0
            env = os.environ.copy()
            env["WEBVIEW2_USER_DATA_FOLDER"] = str(profile)
            env["TRAYCHROME_STATE_DIR"] = str(profile.parent / f"{profile.name}-state")
            env["TRAYCHROME_DESKTOP_TEST_PORT"] = str(port)
            proc = subprocess.Popen([str(exe), *test_shortcuts], cwd=exe.parent, env=env)
            hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype", shown=False),
                            "restarted browser window", pump=backdrop.update)
            wait_for(lambda: (state_dir / "instances" / f"{proc.pid}.json").is_file(),
                     "restarted tray instance ready", pump=backdrop.update)
            assert not visible(hwnd), "ordinary restart should stay in the tray"
            press(0x11, 0x12, 0x10, 0x78)
            wait_for(lambda: visible(hwnd), "boss key reveals the restored session", pump=backdrop.update)
            lift(hwnd, -1)
            foreground(hwnd)
            wait_for(lambda: fixture.seen("ready", "third", 4), "active tab restored on restart", pump=backdrop.update)
            assert bounds(hwnd) == saved_bounds, (bounds(hwnd), saved_bounds)
            assert half_ready(), "saved 50% transparency did not restore"
            ui = ChromeUI(port, hwnd)
            assert ui.eval("document.documentElement.classList.contains('dark') && !!document.querySelector('[data-dock=top]')")
            wait_for(lambda: ui.value(address).endswith("/third"), "saved active tab is selected", pump=backdrop.update)
            press(0x11, 0x09)
            wait_for(lambda: ui.value(address).endswith("/second"), "background tab restored in order", pump=backdrop.update)
            send_message(hwnd, 0x8002, 3, 0)
            assert proc.wait(timeout=10) == 0
            before = (state_dir / "session.json").read_bytes()
            proc = launch(exe, profile, fixture.url + "/temporary", size="720x510", origin=(220, 150), switches=test_shortcuts)
            hwnd = wait_for(lambda: find_main(proc.pid, "TrayChromeRustPrototype"), "temporary browser", pump=backdrop.update)
            wait_for(lambda: fixture.seen("ready", "temporary"), "explicit URL overrides regular restore", pump=backdrop.update)
            send_message(hwnd, 0x8002, 3, 0)
            assert proc.wait(timeout=10) == 0
            assert (state_dir / "session.json").read_bytes() == before, "temporary launch changed saved session"
            result = {"opaque_rgb": full, "at_50_percent_rgb": half, "backdrop_rgb": blue,
                      "fade_samples_page_and_toolbar": fades, "locked_clicks_received_by_desktop": 1, "checks": [
                "WebView2 rendered and pixel alpha blended", "click and drag reached the backdrop through the webpage, and right click through the toolbar",
                "global lock dismissed the open menu and unlock restored webpage input", "boss key hid/restored prior opacity and focus",
                "Toolbar geometry and pixel blending persisted through hide/show", "Theme and address position persisted",
                "HTML audio paused and could be played again", "Ctrl+L/T/Tab/Shift+Tab/W operated without reloading inactive tab",
                "Alt+Left/Right, Ctrl+R, and middle-click tab close worked",
                "Ctrl+Shift+T reopened a closed tab",
                "Tray-first restart restored opacity, bounds, ordered tabs and active selection",
                "An explicit URL launch left the saved session intact",
                "Address/navigation layout, automatic tab row, tab dragging, Clean mode and keyboard opacity slider"
            ]}
            (root / "desktop-check.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
            print(json.dumps(result, indent=2))
        finally:
            stop(proc)
    finally:
        set_cursor(cursor.x, cursor.y)
        backdrop.destroy()
        fixture.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if not args.exe.is_file():
        parser.error(f"missing executable: {args.exe}")
    output = args.output or Path(tempfile.mkdtemp(prefix="traychrome-rust-smoke-"))
    output.mkdir(parents=True, exist_ok=True)
    smoke(args.exe.resolve(), output.resolve())
