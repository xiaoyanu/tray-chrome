"""Exercise the real userscript HTTP bridge with two local origins."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time

from desktop_check import stop, wait_for
from library_check import devtools, eval_js


PAGE = b"""<!doctype html><title>Script HTTP browser fixture</title>
<script>
window.pageMessages = [];
window.httpErrors = [];
window.addEventListener("message", event => {
    if (event.data?.frame === true) window.frameResult = event.data;
});
window.addEventListener("error", event => window.httpErrors.push(event.message));
chrome.webview.addEventListener("message", event => {
    if (event.data?.type === "xhr") window.pageMessages.push({trusted: event.isTrusted, stop: typeof event.stopImmediatePropagation});
}, true);
chrome.webview.postMessage(JSON.stringify({type:"xhr", id:"f".repeat(32),
    script:"demo.user.js", key:"forged", us:"forged", url:location.origin + "/forged"}));
</script>"""

SCRIPT = r"""// ==UserScript==
// @name Native HTTP fixture
// @match http://127.0.0.1/*
// @match http://localhost/*
// @run-at document-end
// @grant GM_xmlhttpRequest
// @grant GM.xmlHttpRequest
// @connect 127.0.0.1
// ==/UserScript==
(async () => {
    const target = "http://127.0.0.1:__PORT__";
    const result = {};
    window.httpStage = "post";
    if (window !== window.top) {
        try {
            const response = await GM.xmlHttpRequest({url:target + "/frame-data", responseType:"text"});
            top.postMessage({frame:true, value:response.responseText}, "*");
        } catch (error) {
            top.postMessage({frame:true, error:String(error.error || error)}, "*");
        }
        return;
    }
    try {
        const request = details => GM.xmlHttpRequest({timeout: 6000, ...details});
        const raw = await request({method: "POST", url: target + "/post", headers: {"X-Test": 'a"b'},
            data: '@一"\\\t\r\n', responseType: "json"});
        result.post = raw.response;
        result.headers = raw.responseHeaders;
        result.url = raw.finalUrl;
        window.httpStage = "anonymous";
        const anonymous = await request({url:target + "/echo", anonymous:true, responseType:"json"});
        result.anonymous = anonymous.response.cookie;
        window.httpStage = "binary";
        const binary = await new Promise((resolve, reject) => GM_xmlhttpRequest({
            url:target + "/binary", responseType:"arraybuffer", onload:resolve, onerror:reject
        }));
        result.binary = [...new Uint8Array(binary.response)];
        window.httpStage = "redirects";
        const error = await request({url:target + "/redirect-deny"}).catch(error => error);
        result.denied = error.error;
        const allowed = await request({url:target + "/redirect-allow", responseType:"json"});
        result.allowed = allowed.response.cookie;
        window.httpStage = "timeout and abort";
        const timeout = await request({url:target + "/slow", timeout:100}).catch(error => error);
        result.timeout = timeout.error;
        const abort = request({url:target + "/slow"}); abort.abort();
        result.abort = (await abort.catch(error => error)).error;
    } catch (error) { result.error = String(error.error || error); }
    window.httpFixture = result;
})();
"""


def check(exe):
    seen = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def send(self, data, content_type):
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            try:
                self.wfile.write(data)
            except (ConnectionAbortedError, ConnectionResetError, BrokenPipeError):
                pass

        def do_POST(self):
            self.do_GET()

        def do_GET(self):
            seen.append(self.path)
            if self.path == "/page":
                self.send_response(200)
                self.send_header("Set-Cookie", "check=secret; Path=/; HttpOnly")
                return self.send(PAGE, "text/html")
            if self.path == "/frame-data":
                self.send_response(200)
                return self.send(b"Frame response", "text/plain")
            if self.path == "/frame":
                self.send_response(200)
                return self.send(b"<!doctype html><title>Child fixture</title>", "text/html")
            if self.path == "/binary":
                self.send_response(200)
                return self.send(bytes([0, 255, 42, 128]), "application/octet-stream")
            if self.path in ("/redirect-deny", "/redirect-allow"):
                self.send_response(302)
                target = f"http://localhost:{self.server.server_port}/forbidden" if self.path.endswith("deny") else "/echo"
                self.send_header("Location", target)
                return self.send(b"", "text/plain")
            if self.path == "/slow":
                time.sleep(1)
            size = int(self.headers.get("Content-Length") or 0)
            data = self.rfile.read(size).decode()
            response = {"cookie": self.headers.get("Cookie", ""), "data": data, "header": self.headers.get("X-Test")}
            self.send_response(200)
            self.send_header("X-Fixture", "private")
            return self.send(json.dumps(response).encode(), "application/json")

        def handle(self):
            try:
                super().handle()
            except (ConnectionAbortedError, ConnectionResetError):
                pass

    with (
        socket.socket() as debugging, tempfile.TemporaryDirectory(prefix="traychrome-http-", ignore_cleanup_errors=True) as temp,
        ThreadingHTTPServer(("127.0.0.1", 0), Handler) as source,
        ThreadingHTTPServer(("127.0.0.1", 0), Handler) as target,
    ):
        debugging.bind(("127.0.0.1", 0))
        port = debugging.getsockname()[1]
        debugging.close()
        threads = [threading.Thread(target=server.serve_forever, daemon=True) for server in (source, target)]
        for thread in threads:
            thread.start()
        temp = Path(temp)
        scripts = temp / "state" / "userscripts"
        scripts.mkdir(parents=True)
        (scripts / "demo.user.js").write_text(SCRIPT.replace("__PORT__", str(target.server_port)), encoding="utf-8")
        env = dict(os.environ, WEBVIEW2_USER_DATA_FOLDER=str(temp / "webview"),
                   TRAYCHROME_STATE_DIR=str(temp / "state"), TRAYCHROME_DESKTOP_TEST_PORT=str(port))
        url = f"http://127.0.0.1:{source.server_port}/page"
        proc = subprocess.Popen([str(exe), "--url", url, "--no-instance-hotkey"], env=env, cwd=exe.parent)
        try:
            tab = wait_for(lambda: next((tab for tab in devtools(port) if tab["url"] == url), None),
                           "script fixture loaded", 24)
            try:
                result = wait_for(lambda: eval_js(tab, "window.httpFixture"), "native HTTP requests finish", 16)
            except AssertionError as error:
                browser = eval_js(tab, "({stage: window.httpStage, errors: window.httpErrors, pageMessages: window.pageMessages})")
                raise AssertionError(f"Browser state {browser}, server requests {seen}") from error
            assert result.get("error") is None, result
            assert result["post"] == {"cookie": "check=secret", "data": '@一"\\\t\r\n', "header": 'a"b'}, result
            assert "X-Fixture: private" in result["headers"]
            assert result["url"] == f"http://127.0.0.1:{target.server_port}/post"
            assert result["anonymous"] == ""
            assert result["binary"] == [0, 255, 42, 128]
            assert "@connect" in result["denied"] and "/forbidden" not in seen
            assert result["allowed"] == "check=secret"
            assert result["timeout"] and result["abort"]
            assert "/forged" not in seen
            assert eval_js(tab, "window.pageMessages") == [], "HTTP replies leaked to a page listener"
            frame_url = json.dumps(f"http://localhost:{target.server_port}/frame")
            eval_js(tab, f"document.body.appendChild(Object.assign(document.createElement('iframe'), "
                         f"{{src:{frame_url}}})); void 0")
            frame = wait_for(lambda: eval_js(tab, "window.frameResult"), "cross-origin frame HTTP response")
            assert frame == {"frame": True, "value": "Frame response"}, frame
            print(json.dumps({"requests": seen, "checks": [
                "callback and Promise HTTP APIs", "cross-origin credentials and anonymous requests",
                "JSON POST with exact body, response headers and binary decode",
                "redirect rules", "timeout and abort", "cross-origin iframe",
                "forged request and page response isolation",
            ]}))
        finally:
            stop(proc)
            for server in (source, target):
                server.shutdown()
            for thread in threads:
                thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    check(parser.parse_args().exe.resolve())
