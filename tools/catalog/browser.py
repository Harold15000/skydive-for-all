"""A Chromium, Chrome or Edge for one test: a profile of its own and, in place of the sites that ask for an account, local
copies of them. It is driven with the DevTools protocol, and only to prepare the test and to look at how it ended: what is
tested is done by the app, with the mouse and the keyboard.

Only the standard library, so that it runs as it is on Windows, macOS and Linux.
"""

import base64
import contextlib
import json
import os
import pathlib
import re
import secrets
import socket
import sqlite3
import struct
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request

FLAGS = [
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--disable-features=Translate,MediaRouter,OptimizationHints",
    "--autoplay-policy=no-user-gesture-required",
    "--password-store=basic",
    # Without the bar that says that this Chrome is for tests, which nobody has at home.
    "--disable-infobars",
    # Never heard: the test may run on a computer with somebody next to it.
    "--mute-audio",
]
#: Seconds for the browser to open, for a page to load and for the keyboard to be in it.
TO_OPEN, TO_LOAD, TO_FOCUS = 30, 20, 5
#: How a page is: the one that says that a site has trouble also loads.
STATE = """(n => n && n.responseStatus >= 400 ? 'error ' + n.responseStatus : document.readyState)(
    performance.getEntriesByType('navigation')[0])"""
#: Whether a page of Google or of YouTube takes this browser for a robot. It shows nothing else then, and it can last for hours.
ROBOT = """location.pathname.startsWith('/sorry/') ||
    document.querySelector('#movie_player')?.getPlayerResponse?.()?.playabilityStatus?.status === 'LOGIN_REQUIRED'"""
#: What Popen needs so that Ctrl+C stops these tests in order, and not what they have open.
APART = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if sys.platform == "win32" else {"start_new_session": True}
#: For the addresses of this computer, whatever proxy it uses for the others.
LOCAL = urllib.request.build_opener(urllib.request.ProxyHandler({}))
#: «Reject all» to the cookies of Google, already answered: a new profile is asked on its first visit, a user is not.
ANSWERED = [
    {"name": "SOCS", "value": "CAI", "domain": domain, "path": "/", "secure": True}
    for domain in (".google.com", ".youtube.com")
]


def taken(port):
    """Whether somebody is already on that port of this computer."""
    with socket.socket() as door:
        door.settimeout(1)
        return door.connect_ex(("127.0.0.1", port)) == 0


class Socket:
    """The client side of a WebSocket, for messages of text."""

    def __init__(self, url):
        place = urllib.parse.urlsplit(url)
        self.raw = socket.create_connection((place.hostname, place.port), timeout=20)
        key = base64.b64encode(secrets.token_bytes(16)).decode()
        self.raw.sendall(
            f"GET {place.path} HTTP/1.1\r\nHost: {place.hostname}:{place.port}\r\nUpgrade: websocket\r\n"
            f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode()
        )
        self.waiting = b""
        while b"\r\n\r\n" not in self.waiting:
            self.waiting += self._more()
        head, self.waiting = self.waiting.split(b"\r\n\r\n", 1)
        if b" 101 " not in head.split(b"\r\n")[0]:
            raise ConnectionError(head.decode(errors="replace"))
        self.raw.settimeout(None)
        self.sending = threading.Lock()

    def _more(self):
        part = self.raw.recv(1 << 16)
        if not part:
            raise ConnectionError("the browser closed")
        return part

    def _take(self, n):
        while len(self.waiting) < n:
            self.waiting += self._more()
        taken, self.waiting = self.waiting[:n], self.waiting[n:]
        return taken

    def send(self, text, kind=1):
        data = text.encode() if isinstance(text, str) else text
        size = len(data)
        if size < 126:
            head = struct.pack("!BB", 0x80 | kind, 0x80 | size)
        elif size < 1 << 16:
            head = struct.pack("!BBH", 0x80 | kind, 0x80 | 126, size)
        else:
            head = struct.pack("!BBQ", 0x80 | kind, 0x80 | 127, size)
        mask = secrets.token_bytes(4)
        repeated = (mask * (size // 4 + 1))[:size]
        masked = (int.from_bytes(data, "big") ^ int.from_bytes(repeated, "big")).to_bytes(size, "big") if size else b""
        with self.sending:
            self.raw.sendall(head + mask + masked)

    def receive(self):
        message = b""
        while True:
            first, second = self._take(2)
            size = second & 0x7F
            if size == 126:
                size = struct.unpack("!H", self._take(2))[0]
            elif size == 127:
                size = struct.unpack("!Q", self._take(8))[0]
            data = self._take(size)
            kind = first & 0x0F
            if kind == 8:
                raise ConnectionError("the browser closed")
            if kind == 9:
                self.send(data, kind=10)
            elif kind != 10:
                message += data
                if first & 0x80:
                    return message.decode()

    def close(self):
        try:
            self.raw.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.raw.close()


class Browser:
    """`replicas`: the folder with the local copies, by the name of the site that each one stands in for."""

    def __init__(self, program, profile, port, pages, replicas=None, language="en-US", size=(1920, 1080), env=None, flags=()):
        self.replicas = replicas or {}
        self.pages = {}
        self.answers = {}
        self.next = 0
        self.lock = threading.Lock()
        self.wire = None
        self.gone = False
        #: Which one it is: «Chrome/141.0.7390.37».
        self.version = None
        if taken(port):
            raise ConnectionError(f"another browser is open on port {port}")
        profile = pathlib.Path(profile)
        self.downloads = profile.parent / "downloads"
        self.downloads.mkdir(parents=True, exist_ok=True)
        (profile / "Default").mkdir(parents=True, exist_ok=True)
        settings = {
            "intl": {"accept_languages": f"{language},{language.split('-')[0]}", "selected_languages": language},
            "download": {"default_directory": str(self.downloads), "prompt_for_download": False},
            "savefile": {"default_directory": str(self.downloads)},
            "credentials_enable_service": False,
        }
        (profile / "Default" / "Preferences").write_text(json.dumps(settings), encoding="utf-8")
        # On Windows and macOS the language of the interface is the one of the system.
        env = dict(env or os.environ, LANGUAGE=language.replace("-", "_"))
        self.log = profile.parent / "browser.log"
        with open(self.log, "wb") as log:
            self.process = subprocess.Popen(
                [program, f"--user-data-dir={profile}", f"--remote-debugging-port={port}", f"--lang={language}",
                 f"--window-size={size[0]},{size[1]}", "--window-position=0,0", *FLAGS, *flags, "about:blank"],
                env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, **APART,
            )
        try:
            self.wire = Socket(self._address(port))
            threading.Thread(target=self._listen, daemon=True).start()
            self.call("Target.setAutoAttach", {"autoAttach": True, "waitForDebuggerOnStart": True, "flatten": True})
            self._until(lambda: self.tabs(), 10, "no tab opened")
            self.call("Storage.setCookies", {"cookies": ANSWERED})
            self.open(pages)
        except BaseException:
            # Nobody else can close it, and the next one would find it there.
            self.close()
            raise

    def _address(self, port):
        deadline = time.monotonic() + TO_OPEN
        while True:
            try:
                with LOCAL.open(f"http://127.0.0.1:{port}/json/version", timeout=5) as answer:
                    said = json.load(answer)
                self.version = said.get("Browser")
                return said["webSocketDebuggerUrl"]
            except OSError as e:
                if time.monotonic() > deadline or self.process.poll() is not None:
                    said = self.log.read_text(encoding="utf-8", errors="replace").strip()
                    raise ConnectionError(f"the browser did not open: {said[-300:] or e}") from e
                time.sleep(0.1)

    def _until(self, ready, seconds, otherwise):
        deadline = time.monotonic() + seconds
        while not ready():
            if time.monotonic() > deadline:
                raise TimeoutError(otherwise)
            time.sleep(0.05)

    def _send(self, method, params=None, session=None):
        with self.lock:
            self.next += 1
            number = self.next
            self.answers[number] = [threading.Event(), None]
        # After that, and not before: if it closes now, whoever reads gives an answer to the ones that are written down.
        if self.gone:
            raise ConnectionError("the browser closed")
        message = {"id": number, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        self.wire.send(json.dumps(message))
        return number

    def call(self, method, params=None, session=None, seconds=20):
        number = self._send(method, params, session)
        done, _ = self.answers[number]
        if not done.wait(seconds):
            raise TimeoutError(method)
        answer = self.answers.pop(number)[1]
        if "error" in answer:
            raise RuntimeError(f"{method}: {answer['error'].get('message')}")
        return answer.get("result", {})

    def _listen(self):
        try:
            while True:
                message = json.loads(self.wire.receive())
                if "id" in message:
                    waiting = self.answers.get(message["id"])
                    if waiting:
                        waiting[1] = message
                        waiting[0].set()
                else:
                    self._event(message)
        except (OSError, ValueError):
            pass
        finally:
            self.gone = True
            for waiting in list(self.answers.values()):
                waiting[1] = {"error": {"message": "the browser closed"}}
                waiting[0].set()

    def _event(self, message):
        """It cannot wait for an answer: it is the one who reads them."""
        method, params, session = message["method"], message.get("params", {}), message.get("sessionId")
        if method == "Target.attachedToTarget":
            target, page = params["targetInfo"], params["sessionId"]
            if target["type"] == "page":
                self.pages[target["targetId"]] = page
                if self.replicas:
                    patterns = [{"urlPattern": f"*://{site}/*"} for site in self.replicas]
                    self._send("Fetch.enable", {"patterns": patterns}, page)
            self._send("Runtime.runIfWaitingForDebugger", {}, page)
        elif method == "Target.detachedFromTarget":
            self.pages = {t: s for t, s in self.pages.items() if s != params["sessionId"]}
        elif method == "Fetch.requestPaused":
            kind = "text/html; charset=utf-8" if params["resourceType"] == "Document" else "text/plain"
            page = self._replica(params["request"]["url"]) if params["resourceType"] == "Document" else None
            headers = [{"name": "Content-Type", "value": kind}, {"name": "Cache-Control", "value": "no-store"}]
            answer = {"requestId": params["requestId"], "responseCode": 200 if page else 404, "responseHeaders": headers}
            self._send("Fetch.fulfillRequest", dict(answer, body=base64.b64encode(page or b"").decode()), session)

    def _replica(self, url):
        folder = self.replicas.get(urllib.parse.urlsplit(url).hostname)
        return pathlib.Path(folder).read_bytes() if folder else None

    def tabs(self):
        found = self.call("Target.getTargets").get("targetInfos", [])
        return [t for t in found if t["type"] == "page"]

    def urls(self):
        return [t["url"] for t in self.tabs()]

    def evaluate(self, script, site=None):
        """What the script gives in the pages of that site: True if any says so and, if not, what the first one says. None, if
        none has anything to say."""
        said = None
        for tab in self.tabs():
            if site is None or re.search(site, tab["url"]):
                value = self._in(tab["targetId"], script)
                if value is True:
                    return True
                said = value if said is None else said
        return said

    def _in(self, tab, script):
        """What the script gives in that tab. None, while it goes from one page to another."""
        with contextlib.suppress(KeyError, RuntimeError, TimeoutError):
            asked = {"expression": script, "returnByValue": True, "awaitPromise": True}
            return self.call("Runtime.evaluate", asked, self.pages[tab]).get("result", {}).get("value")

    def open(self, pages):
        """Each one in a new tab, with the keyboard in the page, as for somebody who was using it."""
        pages = [page for page in pages if page != "about:blank"]
        if not pages:
            return
        blank, opened = self.tabs()[0]["targetId"], []
        for page in pages:
            # Its address goes later, when the local copies are in place in that tab. And the tab does not begin blank: there
            # the keyboard is in the address bar, and sometimes it stays.
            tab = self.call("Target.createTarget", {"url": "data:,"})["targetId"]
            self._until(lambda tab=tab: tab in self.pages, 10, "a tab did not open")
            if trouble := self.call("Page.navigate", {"url": page}, self.pages[tab]).get("errorText"):
                raise ConnectionError(f"{page}: {trouble}")
            opened.append((page, tab))
        self.call("Target.closeTarget", {"targetId": blank})
        deadline = time.monotonic() + TO_LOAD
        for page, tab in opened:
            while (state := self._in(tab, STATE)) != "complete" and time.monotonic() < deadline:
                time.sleep(0.1)
            if state not in ("complete", "interactive"):
                raise TimeoutError(f"{page} did not load: {state}")
        self._until(lambda: self.evaluate("document.hasFocus()") is True, TO_FOCUS,
                    "the keyboard is not in the page: the browser of the test has to be in front")

    def close(self):
        if self.wire:
            with contextlib.suppress(OSError, RuntimeError):
                self.call("Browser.close", seconds=5)
        else:
            self.process.kill()
        try:
            self.process.wait(8)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(8)
        if self.wire:
            self.wire.close()


def preference(profile, name):
    """One of the settings that a browser wrote when it closed: `browser.theme.color_scheme`."""
    value = json.loads((pathlib.Path(profile) / "Default" / "Preferences").read_text(encoding="utf-8"))
    for part in name.split("."):
        value = value.get(part) if isinstance(value, dict) else None
    return value


def visited(profile):
    """The addresses in the history of a browser that is closed."""
    file = pathlib.Path(profile) / "Default" / "History"
    if not file.exists():
        return []
    history = sqlite3.connect(file)
    try:
        return [url for (url,) in history.execute("select url from urls")]
    finally:
        history.close()
