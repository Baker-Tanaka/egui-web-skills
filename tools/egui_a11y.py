#!/usr/bin/env python3
"""Drive an egui web app by role and name through egui_a11y_bridge (window.__egui_a11y).

Standard library only: it launches headless Edge or Chrome itself and talks CDP over a tiny WebSocket client.

  egui_a11y.py outline URL                 print the widget outline (what an agent reads first)
  egui_a11y.py tree URL                    print the full snapshot as JSON
  egui_a11y.py run URL SCRIPT.json [--out DIR]
                                           run steps, stop at the first failure (exit 1), write shots to DIR

Common options: --size 1280x800, --browser PATH, --global __egui_a11y, --ready-timeout 30, --cookie name=value

The page must have installed the bridge (e.g. your app checks for ?a11y=1 and calls egui_a11y_bridge::web::expose).

Script: a list of steps, or {"steps": [...]}. A query (Q) is an object such as
{"role": "Button", "name": "Save"}  — fields: id, role, name, name_exact, value, text, index, clickable.

  {"click": Q}                       AccessKit click (egui's normal clicked() path)
  {"pointer_click": Q}               real mouse click at the centre of the widget (for custom painted widgets)
  {"focus": Q} / {"scroll_into_view": Q}
  {"type": Q, "text": "...", "replace": true}
  {"key": "Enter", "modifiers": ["command"]}
  {"wait_for": Q, "timeout": 10000}  until exactly one... or at least one node matches ("count" to require n)
  {"wait_gone": Q, "timeout": 10000}
  {"expect": Q, "count": 1, "value": "...", "checked": true, "disabled": false, "focused": true}
  {"wait": 500}                      milliseconds
  {"outline": true}                  print the outline
  {"shot": "name"}                   PNG screenshot into --out
  {"eval": "js expression"}          print the value
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

BROWSERS = [
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/microsoft-edge",
]


class StepError(Exception):
    pass


# ───────────── minimal WebSocket (text frames, enough for CDP) ─────────────


class WS:
    def __init__(self, url: str, timeout: float = 60):
        hostport, path = url[len("ws://"):].split("/", 1)
        host, port = hostport.rsplit(":", 1)
        self.sock = socket.create_connection((host, int(port)), timeout=timeout)
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall(
            (f"GET /{path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
             f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        head = b""
        while b"\r\n\r\n" not in head:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise ConnectionError("WebSocket handshake failed")
            head += chunk
        if b" 101 " not in head.split(b"\r\n", 1)[0]:
            raise ConnectionError(head.split(b"\r\n", 1)[0].decode(errors="replace"))
        self.buf = head.split(b"\r\n\r\n", 1)[1]

    def _read(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(1 << 20)
            if not chunk:
                raise ConnectionError("WebSocket closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _frame(self, opcode: int, data: bytes) -> None:
        mask = os.urandom(4)
        n = len(data)
        head = bytes([0x80 | opcode])
        if n < 126:
            head += bytes([0x80 | n])
        elif n < 1 << 16:
            head += bytes([0x80 | 126]) + struct.pack(">H", n)
        else:
            head += bytes([0x80 | 127]) + struct.pack(">Q", n)
        self.sock.sendall(head + mask + bytes(b ^ mask[i & 3] for i, b in enumerate(data)))

    def send(self, text: str) -> None:
        self._frame(1, text.encode())

    def recv(self) -> str:
        parts: list[bytes] = []
        while True:
            b0, b1 = self._read(2)
            n = b1 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._read(8))[0]
            mask = self._read(4) if b1 & 0x80 else None
            data = self._read(n)
            if mask:
                data = bytes(b ^ mask[i & 3] for i, b in enumerate(data))
            op = b0 & 0x0F
            if op == 9:
                self._frame(10, data)
                continue
            if op == 8:
                raise ConnectionError("WebSocket closed")
            if op in (0, 1, 2):
                parts.append(data)
                if b0 & 0x80:
                    return b"".join(parts).decode()


class CDP:
    def __init__(self, ws_url: str):
        self.ws = WS(ws_url)
        self.next_id = 0

    def call(self, method: str, params: dict | None = None, timeout: float = 60) -> dict:
        self.next_id += 1
        mid = self.next_id
        self.ws.send(json.dumps({"id": mid, "method": method, "params": params or {}}))
        end = time.time() + timeout
        while time.time() < end:
            msg = json.loads(self.ws.recv())
            if msg.get("id") == mid:
                if "error" in msg:
                    raise RuntimeError(f"{method}: {msg['error'].get('message')}")
                return msg.get("result", {})
        raise TimeoutError(method)

    def eval(self, expr: str):
        r = self.call("Runtime.evaluate", {"expression": expr, "returnByValue": True, "awaitPromise": True})
        if "exceptionDetails" in r:
            d = r["exceptionDetails"]
            raise RuntimeError((d.get("exception") or {}).get("description") or d.get("text"))
        return r.get("result", {}).get("value")


# ───────────── browser ─────────────


class Browser:
    def __init__(self, exe: str | None):
        exe = exe or next((b for b in BROWSERS if Path(b).exists()), None)
        if not exe:
            sys.exit("egui_a11y: no Edge/Chrome found (use --browser)")
        self.profile = Path(tempfile.mkdtemp(prefix="egui-a11y-"))
        self.proc = subprocess.Popen(
            [exe, "--headless=new", "--remote-debugging-port=0", f"--user-data-dir={self.profile}",
             "--no-first-run", "--no-default-browser-check", "--hide-scrollbars", "--mute-audio", "about:blank"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        port_file = self.profile / "DevToolsActivePort"
        for _ in range(150):
            if port_file.exists() and port_file.read_text().strip():
                self.port = int(port_file.read_text().split()[0])
                return
            time.sleep(0.1)
        self.close()
        sys.exit("egui_a11y: the browser did not open its DevTools port")

    def page(self) -> CDP:
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}/json/new?about:blank", method="PUT")
        return CDP(json.loads(urllib.request.urlopen(req, timeout=10).read())["webSocketDebuggerUrl"])

    def close(self) -> None:
        try:
            os.killpg(self.proc.pid, 15)
            self.proc.wait(5)
        except (ProcessLookupError, subprocess.TimeoutExpired):
            try:
                os.killpg(self.proc.pid, 9)
            except ProcessLookupError:
                pass
        shutil.rmtree(self.profile, ignore_errors=True)


# ───────────── driver ─────────────


class Driver:
    def __init__(self, c: CDP, global_name: str, out: Path | None):
        self.c, self.g, self.out = c, json.dumps(global_name), out

    def js(self, body: str):
        return self.c.eval(f"(()=>{{const a=window[{self.g}];if(!a)throw new Error('bridge not installed');{body}}})()")

    def wait_ready(self, timeout: float) -> None:
        end = time.time() + timeout
        while time.time() < end:
            if self.c.eval(f"!!(window[{self.g}]&&window[{self.g}].snapshot().nodes.length)"):
                return
            time.sleep(0.2)
        raise StepError(f"window[{self.g}] did not appear (does the URL turn the bridge on?)")

    def find(self, q: dict) -> list[dict]:
        r = self.js(f"return a.find({json.dumps(q)})")
        if isinstance(r, dict) and r.get("ok") is False:
            raise StepError(r["error"])
        return r

    def act(self, cmd: dict) -> None:
        r = self.js(f"return a.act({json.dumps(cmd, ensure_ascii=False)})")
        if not r.get("ok"):
            raise StepError(r.get("error"))
        until = r["until"]
        end = time.time() + 10
        while self.js("return a.frame()") < until:
            if time.time() > end:
                raise StepError("the UI stopped producing frames")
            time.sleep(0.03)

    def wait_for(self, q: dict, timeout_ms: int, count: int | None, gone: bool = False) -> list[dict]:
        end = time.time() + timeout_ms / 1000
        while True:
            nodes = self.find(q)
            ok = (not nodes) if gone else (len(nodes) == count if count is not None else bool(nodes))
            if ok:
                return nodes
            if time.time() > end:
                raise StepError(f"timed out waiting for {q} (found {len(nodes)})")
            time.sleep(0.1)

    def pointer_click(self, q: dict) -> None:
        nodes = self.find({k: v for k, v in q.items() if k != "index"})
        i = q.get("index", 0)
        if len(nodes) <= i or not nodes[i].get("rect"):
            raise StepError(f"no visible node for {q}")
        x, y, w, h = nodes[i]["rect"]
        # Rects are relative to the egui canvas; find the canvas egui draws into.
        o = self.c.eval("(()=>{const c=[...document.querySelectorAll('canvas')].sort((a,b)=>"
                        "b.width*b.height-a.width*a.height)[0];const r=c.getBoundingClientRect();return[r.x,r.y]})()")
        px, py = o[0] + x + w / 2, o[1] + y + h / 2
        for t in ("mouseMoved", "mousePressed", "mouseReleased"):
            self.c.call("Input.dispatchMouseEvent", {"type": t, "x": px, "y": py, "button": "left", "clickCount": 1})
        time.sleep(0.1)

    def step(self, s: dict) -> None:
        if "click" in s:
            self.act({"action": "click", "target": s["click"]})
        elif "pointer_click" in s:
            self.pointer_click(s["pointer_click"])
        elif "focus" in s:
            self.act({"action": "focus", "target": s["focus"]})
        elif "scroll_into_view" in s:
            self.act({"action": "scroll_into_view", "target": s["scroll_into_view"]})
        elif "type" in s:
            self.act({"action": "type", "target": s["type"], "text": s["text"], "replace": s.get("replace", True)})
        elif "key" in s:
            self.act({"action": "key", "key": s["key"], "modifiers": s.get("modifiers", [])})
        elif "wait_for" in s:
            self.wait_for(s["wait_for"], s.get("timeout", 10000), s.get("count"))
        elif "wait_gone" in s:
            self.wait_for(s["wait_gone"], s.get("timeout", 10000), None, gone=True)
        elif "expect" in s:
            self.expect(s)
        elif "wait" in s:
            time.sleep(s["wait"] / 1000)
        elif "outline" in s:
            print(self.js("return a.outline()"))
        elif "shot" in s:
            self.shot(s["shot"])
        elif "eval" in s:
            print(json.dumps(self.c.eval(s["eval"]), ensure_ascii=False))
        else:
            raise StepError(f"unknown step {s}")

    def expect(self, s: dict) -> None:
        q = s["expect"]
        nodes = self.find(q)
        if "count" in s and len(nodes) != s["count"]:
            raise StepError(f"expected {s['count']} node(s) for {q}, found {len(nodes)}")
        if not nodes and s.get("count", 1) != 0:
            raise StepError(f"nothing matches {q}")
        n = nodes[q.get("index", 0)] if nodes else {}
        for k in ("value", "checked", "disabled", "focused", "selected", "expanded"):
            if k in s:
                got = n.get(k, False if k in ("disabled", "focused") else None)
                if got != s[k]:
                    raise StepError(f"{q}: expected {k}={s[k]!r}, got {got!r}")

    def shot(self, name: str) -> None:
        if not self.out:
            raise StepError("shot needs --out")
        self.out.mkdir(parents=True, exist_ok=True)
        data = self.c.call("Page.captureScreenshot", {"format": "png"})["data"]
        path = self.out / f"{name}.png"
        path.write_bytes(base64.b64decode(data))
        print(f"shot: {path}")


def open_page(args) -> tuple[Browser, Driver]:
    b = Browser(args.browser)
    c = b.page()
    w, h = (int(v) for v in args.size.split("x"))
    c.call("Page.enable")
    c.call("Emulation.setDeviceMetricsOverride", {"width": w, "height": h, "deviceScaleFactor": 1, "mobile": False})
    for cookie in args.cookie or []:
        name, value = cookie.split("=", 1)
        c.call("Network.setCookie", {"name": name, "value": value, "url": args.url})
    c.call("Page.navigate", {"url": args.url})
    d = Driver(c, args.global_name, Path(args.out) if getattr(args, "out", None) else None)
    try:
        d.wait_ready(args.ready_timeout)
    except StepError:
        b.close()
        raise
    return b, d


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("command", choices=["outline", "tree", "run"])
    p.add_argument("url")
    p.add_argument("script", nargs="?")
    p.add_argument("--out")
    p.add_argument("--size", default="1280x800")
    p.add_argument("--browser")
    p.add_argument("--global", dest="global_name", default="__egui_a11y")
    p.add_argument("--ready-timeout", type=float, default=30)
    p.add_argument("--cookie", action="append", help="name=value, set before loading (repeatable)")
    args = p.parse_args()
    try:
        b, d = open_page(args)
    except StepError as e:
        sys.exit(f"egui_a11y: {e}")
    try:
        if args.command == "outline":
            print(d.js("return a.outline()"))
        elif args.command == "tree":
            print(json.dumps(d.js("return a.snapshot()"), ensure_ascii=False, indent=1))
        else:
            if not args.script:
                sys.exit("egui_a11y: run needs SCRIPT.json")
            script = json.loads(Path(args.script).read_text())
            steps = script["steps"] if isinstance(script, dict) else script
            for i, s in enumerate(steps):
                try:
                    d.step(s)
                except (StepError, RuntimeError) as e:
                    print(f"step {i} {json.dumps(s, ensure_ascii=False)} failed: {e}", file=sys.stderr)
                    sys.exit(1)
            print(f"ok: {len(steps)} step(s)")
    finally:
        b.close()


if __name__ == "__main__":
    main()
