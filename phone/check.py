#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Checks that a hand, that of an iPhone or a made-up one, keeps to PROTOCOL.md. One line for each thing, and it ends with 1 if one of them
is not so.

  check.py --link FILE               all that can be known without knowing what is on the screen. It changes nothing there.
  check.py --link FILE --simulator   on a Mac, besides, a trip through Settings, Safari, Photos, Contacts, Reminders and Maps of that simulator,
                                     which has to be one of iOS 27 in English. Maps ends without permission for the location.
  check.py --link FILE --answers     only whether there is a hand that answers. If there is, nothing is said.

Nobody else can be speaking with that hand meanwhile. It needs Python 3.9, and nothing else."""

import argparse
import http.server
import json
import os
import plistlib
import select
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unicodedata
from urllib.parse import quote, urlencode

HEADERS, BODY, CONNECTIONS = 16 * 1024, 64 * 1024, 16
PATIENCE = 10
NUMBER = (int, float)
ELEMENT = {"id": str, "role": str, "label": str, "frame": [NUMBER], "enabled": bool, "selected": bool, "secure": bool, "lines": bool,
           "search": bool}
APP = {"id": str, "name": str, "pid": int}
STATE = {"app": APP, "size": [NUMBER], "scale": NUMBER, "turn": int, "locked": bool}
CONTROLS = {"Button", "Hyperlink", "MenuItem", "CheckBox", "RadioButton", "TabItem", "ListItem", "Edit", "ComboBox", "Slider"}
ROLES = CONTROLS | {"Key", "Keyboard", "Document", "List", "Pane", "Text", "Image", "Group"}
NOBODY = {"id": "0.0", "role": "Button", "label": "Nothing is called so", "frame": [1, 1, 1, 1]}
HOME, SETTINGS, SAFARI = "com.apple.springboard", "com.apple.Preferences", "com.apple.mobilesafari"
CONTACTS, MAPS, REMINDERS = "com.apple.MobileAddressBook", "com.apple.Maps", "com.apple.reminders"
PHOTOS = "com.apple.mobileslideshow"

contract, simulator, ending = [], [], []


class Wrong(Exception):
    """Something is not as the contract says."""


class Late(Wrong):
    """The phone did not answer in time, as one that is busy opening an app may do."""


def check(when):
    """What it is that is checked goes in the first line of what the function says of itself. It gives back what is worth telling, if any."""
    return lambda function: when.append(function) or function


# MARK: How the hand is spoken to


class Answer:
    def __init__(self, status, headers, body):
        self.status, self.headers, self.body = status, headers, body

    @property
    def json(self):
        if self.headers.get("content-type") != "application/json":
            raise Wrong(f"a {self.status} that does not say it is JSON")
        try:
            return json.loads(self.body)
        except ValueError:
            raise Wrong(f"a {self.status} that is not JSON: {self.body[:80]!r}") from None


class Line:
    """One connection with the hand."""

    def __init__(self, hand):
        self.token = hand.token
        self.socket = hand.connect()
        self.file = self.socket.makefile("rb")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        self.file.close()
        self.socket.close()

    def send(self, method, path, body=None, headers=(), **token):
        """`body`: bytes and text go as they are, and the rest as JSON. `token`: another one, or None for none."""
        if not isinstance(body, (bytes, str, type(None))):
            body = json.dumps(body)
        body = body.encode() if isinstance(body, str) else body
        token = token.get("token", self.token)
        lines = [f"{method} {path} HTTP/1.1", "Host: phone", *headers]
        lines += [] if token is None else [f"Authorization: Bearer {token}"]
        lines += [] if body is None else [f"Content-Length: {len(body)}"]
        self.write("\r\n".join(lines + ["", ""]).encode() + (body or b""))

    def write(self, data):
        try:
            self.socket.sendall(data)
        except (BrokenPipeError, ConnectionResetError):
            pass  # It may have been told why, and have closed.

    def read(self):
        try:
            first = self.file.readline().decode("latin-1").split(" ")
        except socket.timeout:
            raise Wrong(f"there is no answer in {PATIENCE} s") from None
        if len(first) < 2 or first[0] != "HTTP/1.1":
            raise Wrong("the hand closed the connection and did not answer")
        headers = {}
        while line := self.file.readline().decode("utf-8").strip():
            name, _, value = line.partition(":")
            headers[name.lower()] = value.strip()
        return Answer(int(first[1]), headers, self.file.read(int(headers["content-length"])))

    def ask(self, *request, **more):
        self.send(*request, **more)
        return self.read()

    def is_over(self, seconds=2.0):
        """Whether the hand closes it in this time, without a word more."""
        try:
            self.socket.settimeout(seconds)
            return self.file.read(1) == b""
        except socket.timeout:
            return False
        except ConnectionResetError:
            return True


class Hand:
    def __init__(self, link):
        self.place, self.port, self.device, self.token = link["place"], link["port"], link.get("device"), link["token"]

    def connect(self):
        if self.place == "cable":
            line = over_the_cable(self.device, self.port)
        else:
            line = socket.create_connection(("127.0.0.1", self.port), timeout=PATIENCE)
        line.settimeout(PATIENCE)
        return line

    def ask(self, *request, **more):
        """In a connection of its own."""
        with Line(self) as line:
            return line.ask(*request, **more)

    def get(self, path, shape=None, **query):
        """What a question gives, which has to have this shape."""
        path += f"?{urlencode(query, quote_via=quote)}" if query else ""
        answer = self.ask("GET", path)
        if answer.status != 200:
            raise (Late if answer.status == 504 else Wrong)(f"GET {path}: {told(answer)}")
        if shape is not None and not is_like(answer.json, shape):
            raise Wrong(f"GET {path}: it is not what it has to be: {short(answer.json)}")
        return answer.json

    def order(self, path, **body):
        """It has to do it."""
        answer = self.ask("POST", path, body)
        if answer.status != 200 or not is_like(answer.json, {"ms": NUMBER}):
            raise Wrong(f"POST {path} {short(body)}: {told(answer)}")

    def refuses(self, status, code, *request, **more):
        """It has to say no in this way. Whatever goes in one of these would do no harm if it were done."""
        expect(self.ask(*request, **more), status, code, *request)

    def cuts(self, *request, **more):
        """It has to say that it cannot be read, and close."""
        with Line(self) as line:
            expect(line.ask(*request, **more), 400, "bad_request", *request)
            if not line.is_over():
                raise Wrong("it says that it cannot be read, and the connection goes on")

    def state(self):
        state = self.get("/v1/state")
        focus, under = state.pop("focus", "missing"), state.pop("under", "missing")
        if not is_like(state, STATE) or len(state["size"]) != 2 or state["turn"] not in (1, 2, 3, 4):
            raise Wrong(f"it is not a state: {short(state)}")
        if under is not None and not is_like(under, APP):
            raise Wrong(f"it does not say what is seen under what is in front: {short(under)}")
        return {**state, "focus": None if focus is None else element(focus), "under": under}

    def controls(self, name=None, **more):
        found = self.get("/v1/controls", {"controls": list}, **({} if name is None else {"name": name}), **more)
        return [element(e) for e in found["controls"]]

    def at(self, x, y):
        return [element(e) for e in self.get("/v1/at", {"lineage": list}, x=x, y=y)["lineage"]]

    def screen(self, **query):
        answer = self.ask("GET", "/v1/screen?" + urlencode(query))
        if answer.status not in (200, 304):
            raise Wrong(f"GET /v1/screen: {told(answer)}")
        return answer


def whole(line, length):
    """This many bytes, though they come in several times."""
    data = b""
    while len(data) < length:
        more = line.recv(length - len(data))
        if not more:
            raise Wrong("usbmuxd closed the connection and did not answer")
        data += more
    return data


def over_the_cable(device, port):
    """That port of the iPhone, through usbmuxd: the program of the system that speaks with it. What goes and comes is a property list after
    four numbers: the length of it all, the version, the kind of message and one that comes back."""
    where = os.environ.get("USBMUXD_SOCKET_ADDRESS") or "UNIX:/var/run/usbmuxd"

    def ask(**what):
        line = socket.socket(socket.AF_UNIX)
        line.settimeout(PATIENCE)
        line.connect(where.partition(":")[2])
        body = plistlib.dumps({"ClientVersionString": "check", "ProgName": "check", "kLibUSBMuxVersion": 3, **what})
        line.sendall(struct.pack("<4I", 16 + len(body), 1, 8, 1) + body)
        length = struct.unpack("<4I", whole(line, 16))[0]
        return line, plistlib.loads(whole(line, length - 16))

    line, said = ask(MessageType="ListDevices")
    line.close()
    plugged = {d["DeviceID"]: d["Properties"]["SerialNumber"] for d in said["DeviceList"] if d["Properties"].get("ConnectionType") == "USB"}
    its = [n for n, id in plugged.items() if not device or id.replace("-", "").lower() == device.replace("-", "").lower()]
    if len(its) != 1:
        raise Wrong("that iPhone is not plugged in" if device or not its else "there are several devices plugged in: which one?")
    # The port goes with its highest byte first.
    line, said = ask(MessageType="Connect", DeviceID=its[0], PortNumber=socket.htons(port))
    if said.get("Number") != 0:
        raise Wrong("nothing listens in that port of the iPhone" if said.get("Number") == 3 else f"usbmuxd does not open it: {said.get('Number')}")
    return line


# MARK: What has to come


def is_like(value, shape):
    """`shape`: a type or several, a list with that of each one, or an object with that of each part. Nothing can be missing nor left over."""
    if isinstance(shape, dict):
        return isinstance(value, dict) and value.keys() == shape.keys() and all(is_like(value[name], shape[name]) for name in shape)
    if isinstance(shape, list):
        return isinstance(value, list) and all(is_like(one, shape[0]) for one in value)
    return type(value) in shape if isinstance(shape, tuple) else type(value) is shape


def element(e):
    if not is_like(e, ELEMENT) or len(e["frame"]) != 4 or e["role"] not in ROLES or min(e["frame"][2:]) < 0:
        raise Wrong(f"it is not an element: {short(e)}")
    return e


def middle(e):
    x, y, w, h = e["frame"]
    return x + w / 2, y + h / 2


def short(value):
    text = value if isinstance(value, str) else json.dumps(value, default=repr)
    return text if len(text) < 160 else text[:157] + "…"


def told(answer):
    return f"{answer.status} {short(answer.body.decode('utf-8', 'replace'))}"


def expect(answer, status, code, *request):
    if answer.status != status or not is_like(answer.json, {"error": str, "message": str}) or answer.json["error"] != code:
        raise Wrong(f"{' '.join(short(part) for part in request)}: {told(answer)}, and it had to be {status} {code}")


def places(header):
    """`x,y,w,h;x,y,w,h`"""
    return [[float(side) for side in place.split(",")] for place in header.split(";")] if header else []


def pixels(jpeg):
    """How wide and high it is. It has to be a baseline one: the app reads no other."""
    at = 2
    while jpeg[:2] == b"\xff\xd8" and jpeg[at:at + 1] == b"\xff":
        kind, length = jpeg[at + 1], int.from_bytes(jpeg[at + 2:at + 4], "big")
        if kind == 0xC0:
            height, width = struct.unpack(">2H", jpeg[at + 5:at + 9])
            return width, height
        if kind in (0xC1, 0xC2, 0xC3, 0xDA):
            break
        at += 2 + length
    raise Wrong(f"the picture is not a baseline JPEG: {jpeg[:4].hex()}")


def magenta(jpeg, height):
    """The left, the top, the right and the bottom of what is of that colour in a picture as high as that. Only on a Mac: `sips` reads it."""
    with tempfile.TemporaryDirectory() as folder:
        picture, dots = f"{folder}/picture.jpg", f"{folder}/picture.bmp"
        with open(picture, "wb") as file:
            file.write(jpeg)
        subprocess.run(["sips", "-Z", str(height), "-s", "format", "bmp", picture, "--out", dots], capture_output=True, check=True, timeout=20)
        with open(dots, "rb") as file:
            data = file.read()
    start, width, lines, bits = struct.unpack("<I4xii2xH", data[10:30])
    found = []
    for line in range(abs(lines)):
        y, row = line if lines < 0 else lines - 1 - line, start + line * ((bits * width + 31) // 32 * 4)
        for x in range(0, width, 3):
            blue, green, red = data[row + x * bits // 8:][:3]
            if red > 190 and green < 90 and blue > 190:
                found.append((x, y))
    if not found:
        raise Wrong("there is nothing of that colour in the picture")
    xs, ys = zip(*found)
    return min(xs), min(ys), max(xs), max(ys)


# MARK: The contract


@check(contract)
def hello(hand):
    """it says which version of the contract it speaks, and nothing that tells whose phone it is"""
    said = hand.get("/v1/hello", {"hand": int, "system": str, "model": str, "simulator": bool})
    if said["hand"] != 1:
        raise Wrong(f"it is the version {said['hand']}, and this looks at the 1")
    return f"{said['system']}, {said['model']}"


@check(contract)
def without_the_token(hand):
    """without the token, or with one that is almost it: 401, whatever it asks for"""
    good = hand.token
    for token in (None, "", good[:-1], good + "0", good[:-1] + ("1" if good[-1] == "0" else "0")):
        for request in (("GET", "/v1/state"), ("POST", "/v1/key", {"key": "none"}), ("GET", "/v1/nothing"), ("POST", "/v1/touch", "{")):
            hand.refuses(401, "no_token", *request, token=token)
    with Line(hand) as line:
        line.write(b"POST /v1/type HTTP/1.1\r\nContent-Length: 60000\r\n\r\n")
        expect(line.read(), 401, "no_token", "without waiting for the body")


@check(contract)
def only_from_here(hand):
    """it listens only on 127.0.0.1"""
    if hand.place != "local":
        return "it cannot be looked at through the cable"
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as one:
        try:
            # Nothing is sent: it is to know which address this computer would do it from.
            one.connect(("192.0.2.1", 9))
        except OSError:
            return "this computer has no other address"
        other = one.getsockname()[0]
    try:
        socket.create_connection((other, hand.port), timeout=2).close()
    except OSError:
        return
    raise Wrong("something listens in that port of the address that this computer has for the others")


@check(contract)
def from_a_page(hand):
    """with Origin, which is what a web page brings: 403"""
    for origin in ("http://127.0.0.1", "https://example.com", "null"):
        hand.refuses(403, "from_a_page", "GET", "/v1/state", headers=[f"Origin: {origin}"])
    hand.refuses(401, "no_token", "GET", "/v1/state", headers=["Origin: null"], token=None)


@check(contract)
def long_ones(hand):
    """16 KB of headers and 64 KB of body fit: with more, 400, and it closes"""
    if hand.ask("GET", "/v1/hello", headers=["X-Room: " + "a" * (HEADERS - 300)]).status != 200:
        raise Wrong("almost 16 KB of headers do not fit")
    hand.cuts("GET", "/v1/hello", headers=["X-Room: " + "a" * (HEADERS + 300)])
    body = b'{"key": "none"}'.ljust(BODY)
    hand.refuses(422, "bad_key", "POST", "/v1/key", body)
    hand.cuts("POST", "/v1/key", body + b" ")
    hand.cuts("POST", "/v1/key", headers=["Content-Length: 100000000"])


@check(contract)
def unreadable(hand):
    """what cannot be read, what is missing, what is left over and what is of another kind: 400"""
    touches = ["", "{", "[]", {}, {"fingers": []}, {"fingers": "up"}, {"fingers": [[[1, 1, 0]]]}, {"fingers": [[[1, 1], [1, 1]]]}]
    touches += [{"fingers": [[[1, 1, start], [1, 1, end]]]} for start, end in ((50, 0), (0, 10_001), (0, "1"), (None, 1))]
    finger = [[1, 1, 0], [1, 1, 1]]
    touches += [{"fingers": [finger] * 11}, {"fingers": [finger], "in": NOBODY}, {"fingers": [finger], "on": "Done"}]
    for odd in ({"frame": [1, 1]}, {"label": 1}, {"name": "a"}, {"enabled": 1}, {"selected": "no"}, {"secure": None}, {"lines": []}, {"search": 1}):
        touches.append({"fingers": [finger], "on": {**NOBODY, **odd}})
    touches.append({"fingers": [finger], "on": {}})
    bodies = {
        "/v1/touch": touches,
        "/v1/type": ["", {}, {"text": 1}, {"text": ""}, {"text": "a" * 201}, {"text": "a", "in": NOBODY}, {"text": "a", "into": "Name"}],
        "/v1/key": ["", {}, {"key": 1}, {"key": "a", "modifiers": "cmd"}, {"key": "a", "modifiers": [1]}, {"key": "a", "with": ["cmd"]},
                    {"key": "a", "into": "Name"}],
        "/v1/button": ["", {}, {"button": "none"}, {"button": "home", "times": 2}],
        "/v1/open": ["", {}, {"id": 1}, {"id": "com.example.nothing", "name": "Nothing"}, {"id": SETTINGS, "link": 1},
                     {"id": SETTINGS, "link": "sms:7700900123"}, {"id": SETTINGS, "link": "https://example.com/a b"}],
        "/v1/awake": ["", {}, {"process": "1"}, {"process": 0}, {"process": -1}, {"process": 1.5}, {"process": 1, "id": "com.example.nothing"}],
    }
    for path, all_of_them in bodies.items():
        for body in all_of_them:
            hand.refuses(400, "bad_request", "POST", path, body)
    questions = ["at", "at?x=1", "at?x=1&y=up", "at?x=nan&y=1", "at?x=%zz&y=1", "value"]
    questions += ["screen?quality=" + quality for quality in ("0", "101", "high")] + ["controls?hidden=yes"]
    for question in questions:
        hand.refuses(400, "bad_request", "GET", "/v1/" + question)
    with Line(hand) as line:
        line.write(f"GET /v1/hello HTTP/1.0\r\nAuthorization: Bearer {hand.token}\r\n\r\n".encode())
        expect(line.read(), 400, "bad_request", "HTTP/1.0")
    hand.refuses(400, "bad_request", "POST", "/v1/key", headers=["Transfer-Encoding: chunked"])


@check(contract)
def nowhere(hand):
    """what does not exist: 404"""
    for request in (("GET", "/"), ("GET", "/v1/nothing"), ("GET", "/v1/touch"), ("POST", "/v1/nothing", {}), ("DELETE", "/v1/state")):
        hand.refuses(404, "not_found", *request)
    hand.refuses(404, "no_app", "POST", "/v1/open", {"id": "com.example.nothing"})


@check(contract)
def keys(hand):
    """a key that does not exist, or that does nothing with that other one held: 422"""
    for key, *held in (("none",), ("",), ("ab",), ("a", "hyper"), ("\uf700",), ("backspace", "cmd"), ("delete", "option")):
        hand.refuses(422, "bad_key", "POST", "/v1/key", {"key": key, "modifiers": held})


@check(contract)
def one_after_another(hand):
    """a connection stays open, and answers in order"""
    with Line(hand) as line:
        for _ in range(3):
            if line.ask("GET", "/v1/hello").json["hand"] != 1 or line.ask("GET", "/v1/nothing").status != 404:
                raise Wrong("the second question of a connection does not get its answer")
        line.send("GET", "/v1/hello")
        line.send("GET", "/v1/state")
        first, second = line.read().json, line.read().json
        if "hand" not in first or "app" not in second:
            raise Wrong("two questions sent at once do not get their answers in order")


@check(contract)
def cut_short(hand):
    """who leaves in the middle of a request, or before its answer, leaves nothing broken"""
    head = f"POST /v1/key HTTP/1.1\r\nAuthorization: Bearer {hand.token}\r\n"
    for data in (b"", head[:40].encode(), f"{head}Content-Length: 50\r\n\r\n".encode(), f'{head}Content-Length: 50\r\n\r\n{{"key"'.encode()):
        for _ in range(3):
            with Line(hand) as line:
                line.write(data)
    for _ in range(5):
        with Line(hand) as line:
            line.send("GET", "/v1/screen")
            # So that it closes at once, without what it has not read.
            line.socket.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    hand.get("/v1/hello")


@check(contract)
def state(hand):
    """the state has all its parts, and is asked for in milliseconds"""
    with Line(hand) as line:
        times = []
        for _ in range(30):
            start = time.monotonic()
            line.ask("GET", "/v1/state")
            times.append((time.monotonic() - start) * 1000)
    now, usual = hand.state(), sorted(times)[len(times) // 2]
    width, height = now["size"]
    if (width > height) != (now["turn"] in (3, 4)):
        raise Wrong(f"its size, {width}x{height}, is not that of the turn {now['turn']}")
    if usual > 100:
        raise Wrong(f"it takes {usual:.0f} ms")
    return f"{usual:.1f} ms, {max(times):.0f} the slowest"


@check(contract)
def picture(hand):
    """the picture is a JPEG with the pixels of the phone, never turned, and says what it is of"""
    now, times = hand.state(), []
    for quality in (10, 60, 95):
        start = time.monotonic()
        answer = hand.screen(quality=quality)
        times.append(((time.monotonic() - start) * 1000, len(answer.body)))
    if answer.headers.get("content-type") != "image/jpeg" or not answer.headers.get("x-hash"):
        raise Wrong(f"its headers are not those of a picture: {short(answer.headers)}")
    size = "x".join(f"{side:.0f}" for side in now["size"])
    said = [answer.headers.get(name) for name in ("x-app", "x-under", "x-turn", "x-size")]
    known = [now["app"]["id"], now["under"] and now["under"]["id"], str(now["turn"]), size]
    if said != known:
        raise Wrong(f"it says {said}, and the state {known}")
    upright = sorted(side * now["scale"] for side in now["size"])
    if [abs(a - b) > 1 for a, b in zip(pixels(answer.body), upright)] != [False, False]:
        raise Wrong(f"it is of {pixels(answer.body)}, and the phone has {upright}")
    if not times[0][1] < times[2][1]:
        raise Wrong("the quality changes nothing")
    is_secret = now["focus"] is not None and now["focus"]["secure"]
    if is_secret != ("x-cover" in answer.headers):
        raise Wrong("there is a password, and nothing to cover" if is_secret else "there is something to cover, and no password")
    for x, y, w, h in places(answer.headers.get("x-cover")) + places(answer.headers.get("x-keyboard")):
        if min(w, h) <= 0 or x >= now["size"][0] or y >= now["size"][1]:
            raise Wrong("what is to be covered, or the keyboard, is not on the screen")
    return f"{times[1][0]:.0f} ms and {times[1][1] / 1000:.0f} KB"


@check(contract)
def same_picture(hand):
    """the same screen is not sent again: 304, with the same headers and without a body"""
    with Line(hand) as line:
        seen = line.ask("GET", "/v1/screen").headers["x-hash"]
        # The clock, or a cursor that blinks, make it another one.
        for _ in range(20):
            answer = line.ask("GET", "/v1/screen?seen=" + quote(seen))
            if answer.status == 304:
                break
            seen = answer.headers["x-hash"]
        else:
            raise Wrong("there are no two pictures alike in 20: is something moving?")
        if answer.body or answer.headers.get("x-hash") != seen or not {"x-turn", "x-size", "x-app"} <= answer.headers.keys():
            raise Wrong(f"its headers are not all there: {short(answer.headers)}")
        if "x-keyboard" in answer.headers:
            raise Wrong("it brings X-Keyboard, which goes only with a new picture")
        if line.ask("GET", "/v1/hello").status != 200:
            raise Wrong("after it, the connection is of no use")
    if hand.screen(seen="other").status != 200:
        raise Wrong("with the hash of another one, it has to be sent")


@check(contract)
def controls(hand):
    """what can be touched is on the screen, is not of the keyboard and is found by its name"""
    now, start = hand.state(), time.monotonic()
    found, took = hand.controls(), (time.monotonic() - start) * 1000
    for e in found:
        x, y = middle(e)
        if e["role"] not in CONTROLS or not (0 <= x <= now["size"][0] and 0 <= y <= now["size"][1]):
            raise Wrong(f"it cannot be touched: {short(e)}")
    if hand.controls("zzzqqqxxx"):
        raise Wrong("there is something for a name that nothing has")
    named = [e for e in found if len(e["label"]) > 3 and e["role"] != "Edit"][:5]
    for e in named:
        # Without its accents, and with small letters for the big ones.
        plain = "".join(c for c in unicodedata.normalize("NFD", e["label"][:40]) if not unicodedata.combining(c)).swapcase()
        if e["label"] not in [other["label"] for other in hand.controls(plain)]:
            raise Wrong(f"{plain!r} does not find {e['label']!r}")
    return f"{len(found)} in {took:.0f} ms, {len(named)} looked for"


@check(contract)
def under_a_finger(hand):
    """a touch in the middle of a control is for it, and it is called there the same"""

    def first(point):
        """What does something when it is touched there."""
        return next(((e["id"], e["label"]) for e in hand.at(*point) if e["role"] in CONTROLS), None)

    # What moves can be somewhere else when it is asked for: it gets another go.
    for _ in range(3):
        found = hand.controls()[:8]
        lost = [e for e in found if (e["id"], e["label"]) != first(middle(e))]
        if not lost:
            break
    else:
        raise Wrong(f"it is not there: {short(lost[0])}")
    width, height = hand.state()["size"]
    if len(hand.at(width / 2, height / 2)) > 12:
        raise Wrong("it gives more than 12 things")
    if hand.at(width + 50, height + 50):
        raise Wrong("it gives something out of the screen")
    return f"{len(found)} looked at"


@check(contract)
def apps(hand):
    """each app comes with its id and its name"""
    return f"{len(hand.get('/v1/apps', {'apps': [{'id': str, 'name': str}]})['apps'])} of them"


@check(contract)
def not_there(hand):
    """what is not there is neither touched, nor written in, nor read: 409, or 403 in a password"""
    now = hand.state()
    width, height = now["size"]
    for point, on in (([width + 5, 5], {}), ([width, 5], {}), ([5, height], {}), ([5, height + 5], {"on": NOBODY}), ([-5, 5], {"on": None})):
        hand.refuses(409, "moved", "POST", "/v1/touch", {"fingers": [[[*point, 0], [*point, 20]]], **on})
    focus = now["focus"]
    no = (403, "secure_field") if focus and focus["secure"] else (409, "moved")
    hand.refuses(*no, "POST", "/v1/type", {"text": "a", "into": NOBODY})
    hand.refuses(*no, "POST", "/v1/key", {"key": "a", "into": NOBODY})
    hand.refuses(*no, "GET", "/v1/value?id=0.0")
    if not focus:
        hand.refuses(409, "moved", "POST", "/v1/touch", {"fingers": [[[width / 2, 5, 0], [width / 2, 5, 20]]], "on": NOBODY})
        hand.refuses(409, "moved", "POST", "/v1/type", {"text": "a"})
        return "nothing has the keyboard"
    if not focus["secure"]:
        if not isinstance(hand.get("/v1/value", {"value": str}, id=focus["id"])["value"], str):
            raise Wrong("the value of the field is not a text")
        return "a field has the keyboard"
    hand.refuses(*no, "POST", "/v1/type", {"text": "a"})
    hand.refuses(*no, "POST", "/v1/key", {"key": "a"})
    hand.refuses(*no, "GET", "/v1/value?id=" + quote(focus["id"]))
    return "a password has the keyboard"


@check(contract)
def what_a_person_does(hand):
    """only in a simulator can it be turned and locked"""
    if hand.get("/v1/hello")["simulator"]:
        for body in ({}, {"turn": 5}, {"turn": "3"}, {"press": "home"}):
            hand.refuses(400, "bad_request", "POST", "/v1/simulator", body)
    else:
        hand.refuses(404, "not_found", "POST", "/v1/simulator", {"turn": 5})


class Quiet:
    """Three connections from now on: one has shown the token and says nothing more, one says nothing, and one says a letter now and then."""

    def __init__(self, hand):
        self.known, self.silent, self.slow = Line(hand), Line(hand), Line(hand)
        self.known.ask("GET", "/v1/hello")
        self.start, self.lasted = time.monotonic(), {}
        self.watches = [threading.Thread(target=self.look, args=(name,), daemon=True) for name in ("silent", "slow")]
        for watch in self.watches:
            watch.start()

    def look(self, name):
        line = getattr(self, name)
        while time.monotonic() < self.start + 20:
            if name == "slow":
                line.write(b"G")
            if select.select([line.socket], [], [], 1)[0] and line.is_over():
                self.lasted[name] = time.monotonic() - self.start
                return


@check(ending)
def quiet_ones(hand):
    """who does not show the token is cut off in 10 seconds, whatever it sends, and who has shown it can be idle for longer"""
    for watch in hand.quiet.watches:
        watch.join()
    for name in ("silent", "slow"):
        lasted = hand.quiet.lasted.get(name)
        if lasted is None or not 9 < lasted < 13:
            raise Wrong(f"the {name} one is " + ("not cut off" if lasted is None else f"cut off after {lasted:.1f} s"))
    time.sleep(max(0, hand.quiet.start + 13 - time.monotonic()))
    hand.quiet.known.socket.settimeout(PATIENCE)
    if hand.quiet.known.ask("GET", "/v1/hello").status != 200:
        raise Wrong("the one that had shown it does not get an answer any more")
    for line in (hand.quiet.known, hand.quiet.silent, hand.quiet.slow):
        line.close()
    return ", ".join(f"{lasted:.1f} s" for lasted in hand.quiet.lasted.values())


@check(ending)
def too_many(hand):
    """16 connections fit: one more gets a 503 and is closed, until another leaves"""
    lines = []
    try:
        for n in range(CONNECTIONS):
            lines.append(Line(hand))
            answer = lines[-1].ask("GET", "/v1/hello")
            if answer.status != 200:
                raise Wrong(f"number {n + 1}: {told(answer)}. Is somebody else speaking with the hand?")
        with Line(hand) as more:
            expect(more.ask("GET", "/v1/hello"), 503, "busy", "number 17")
            if not more.is_over():
                raise Wrong("number 17 is not closed")
        lines.pop().close()
        wait("there is room again when one leaves", lambda: hand.ask("GET", "/v1/hello").status == 200, 2)
    finally:
        for line in lines:
            line.close()


@check(ending)
def strangers(hand):
    """who has not shown the token gives its place up to who has it"""
    lines = [Line(hand) for _ in range(CONNECTIONS)]
    try:
        with Line(hand) as known:
            if known.ask("GET", "/v1/hello").status != 200:
                raise Wrong("with 16 that say nothing, nobody else gets an answer")
            if not select.select([line.socket for line in lines], [], [], 1)[0]:
                raise Wrong("nobody has left")
    finally:
        for line in lines:
            line.close()


def patiently(do):
    """In a Mac that is busy, what is measured in milliseconds gets three goes."""
    for left in (2, 1, 0):
        try:
            return do()
        except Wrong:
            if not left:
                raise


def wait(what, is_so, seconds=5.0):
    """What it gives as soon as it is something."""
    limit = time.monotonic() + seconds
    while True:
        try:
            found = is_so()
        except Late:
            found = None
        if found:
            return found
        if time.monotonic() > limit:
            raise Wrong(f"not in {seconds:g} s: {what}")
        time.sleep(0.05)


# MARK: The simulator

PAGE = b"""<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>phone/check.py</title>
<style>
  body { font: 20px sans-serif; margin: 10px; -webkit-user-select: none; touch-action: manipulation }
  /* With the keyboard there, Safari can zoom with two taps, as in any other page: three of them must not do it. */
  body:has(#name:focus) { touch-action: auto }
  button, input, textarea { font: inherit; display: block; box-sizing: border-box; width: 16em; margin: 0 0 8px; padding: 6px }
  label { display: block; margin: 0 0 8px }
  label input { display: inline; width: auto; margin: 0 }
  #pad { width: 16em; height: 110px; margin: 0 0 8px; background: #ddd; touch-action: none }
  #below { background: #f0f }
</style>
<div id="pad" role="img" aria-label="Pad"></div>
<button id="first">First button</button>
<button id="second">Second button</button>
<input id="name" aria-label="Full name" autocomplete="off" autocapitalize="off">
<input id="secret" aria-label="Secret word" type="password" autocomplete="off">
<textarea id="notes" aria-label="Some notes" rows="2"></textarea>
<input id="photo" aria-label="Your photo" type="file" accept="image/*">
<label><input id="post" type="checkbox"> By post, to your house</label>
<label><input id="morning" type="radio" name="when"> In the morning</label>
<label><input id="evening" type="radio" name="when"> In the evening</label>
<input id="below" aria-label="Another secret" type="password" autocomplete="off" value="written before">
<script>
  const [pad, name_, secret] = ['pad', 'name', 'secret'].map(id => document.getElementById(id))
  let n = 0
  function say(e) {
    const finger = e.changedTouches?.[0], corner = pad.getBoundingClientRect()
    const said = { n: n++, what: e.type, id: e.target.id, ms: e.timeStamp, fingers: e.touches?.length }
    if (finger) Object.assign(said, { x: finger.clientX - corner.x, y: finger.clientY - corner.y })
    if (e.type == 'input') said.value = e.target.value
    fetch('/said', { method: 'POST', body: JSON.stringify(said) })
  }
  for (const what of ['touchstart', 'touchmove', 'touchend', 'click', 'input']) document.addEventListener(what, say)
  name_.addEventListener('keydown', e => { if (e.key == 'Enter') secret.focus() })
</script>
</html>"""


class Page(http.server.ThreadingHTTPServer):
    """The page that is touched, which tells here what comes to it."""

    daemon_threads = True

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            self.server.asked.append(self.path)
            self.give(PAGE)

        def do_POST(self):
            self.server.said.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            self.give(b"")

        def give(self, body):
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def __init__(self):
        super().__init__(("127.0.0.1", 0), self.Handler)
        self.asked, self.said = [], []
        threading.Thread(target=self.serve_forever, daemon=True).start()

    @property
    def address(self):
        return f"127.0.0.1:{self.server_port}/"

    def heard(self, *whats):
        """What it has said of these kinds, in the order it happened."""
        return sorted((e for e in list(self.said) if e["what"] in whats), key=lambda e: e["n"])


class Simulator:
    """What a person does with the phone, and with the simulator."""

    def __init__(self, hand):
        self.hand, self.id, self.page = hand, hand.device, Page()
        self.word, self.start_time = "word" + os.urandom(4).hex(), time.time()
        self.kept = self.files()
        self.has_page = False

    def simctl(self, *words):
        done = subprocess.run(["xcrun", "simctl", *words], capture_output=True, text=True, timeout=60)
        if done.returncode:
            raise Wrong(f"simctl {words[0]}: {done.stderr.strip()[-200:]}")
        return done.stdout

    def files(self):
        """How many files XCTest has left in the simulator."""
        folder = self.simctl("getenv", self.id, "SIMULATOR_SHARED_RESOURCES_DIRECTORY").split("\n")[0] + "/Containers/Data/InternalDaemon"
        return self.simctl("spawn", self.id, "/usr/bin/find", folder, "-path", "*/tmp/Attachments/*", "-type", "f").count("\n")

    def start(self, app):
        """From its beginning."""
        self.simctl("launch", "--terminate-running-process", self.id, app, "-AppleLanguages", "(en)")
        self.in_front(app)

    def in_front(self, app, seconds=12.0):
        wait(f"{app} in front", lambda: self.hand.state()["app"]["id"] == app, seconds)
        self.rest()

    def rest(self):
        """Waits until nothing moves, or goes on if something always does."""
        limit, seen = time.monotonic() + 3, ""
        while time.monotonic() < limit:
            answer = self.hand.ask("GET", "/v1/screen?" + urlencode({"seen": seen, "quality": 20}))
            if answer.status == 304:
                return
            seen = answer.headers.get("x-hash", "")
            time.sleep(0.1)

    def open_page(self):
        """In another tab, as Safari does with what comes from out of it. After that, Safari opens it by itself from its beginning."""
        self.start(SAFARI)
        if not self.has_page:
            self.simctl("openurl", self.id, "http://" + self.page.address)
            self.has_page = True
        self.find("First button", 15)
        self.rest()

    def unlock(self):
        """One without a passcode opens in this way."""
        self.simctl("launch", self.id, SETTINGS)
        wait("it is open again", lambda: not self.hand.state()["locked"])

    def find(self, name, seconds=6.0):
        """The control that is called so and, if there is none, one that has that in its name."""

        def there():
            found = self.hand.controls(name)
            return [e for e in found if e["label"] == name][-1:] or found[-1:]

        return wait(f"nothing is called {name}", there, seconds)[0]

    def touch(self, *fingers, **on):
        self.hand.order("/v1/touch", fingers=fingers, **on)

    def scroll(self, *ways):
        """What is on the screen goes up as many points as each one says, or down if it is less than zero, with a finger for each one."""
        fingers = []
        for n, way in enumerate(ways):
            sign, start, end = (1 if way > 0 else -1), 300 * n, abs(way) + 12
            steps = ((0, 0), (12, 34), (end, 200), (end - 1, 220), (end, 240))
            fingers.append([[200, 420 + sign * (220 - far), start + ms] for far, ms in steps])
        self.touch(*fingers)
        self.rest()

    def tap(self, name, **more):
        """With the name of what is there, as the app does. If it moves away meanwhile, it is looked for again."""
        for go in range(4):
            e = self.find(name, **more)
            x, y = middle(e)
            answer = self.hand.ask("POST", "/v1/touch", {"fingers": [[[x, y, 0], [x, y, 30]]], "on": e})
            if answer.status == 200:
                return e
            if answer.status != 409:
                break
            time.sleep(0.2)
        raise Wrong(f"it cannot be touched: {name}: {told(answer)}")

    def type(self, text, **into):
        self.hand.order("/v1/type", text=text, **into)

    def key(self, key, *held):
        self.hand.order("/v1/key", key=key, modifiers=held)

    def focus(self, name):
        """Waits until the field that is called so has the keyboard."""
        return wait(f"the keyboard in {name}", lambda: (lambda f: f if f and f["label"] == name else None)(self.hand.state()["focus"]))

    def value(self):
        focus = self.hand.state()["focus"]
        return self.hand.get("/v1/value", {"value": str}, id=focus["id"])["value"]

    def shows(self, app):
        """Waits until what is seen under what is in front is of this one, and looks at whether the picture says so too."""

        def under():
            state = self.hand.state()["under"]
            return state["id"] if state else None

        wait(f"the state says {app or 'nothing'} under what is in front", lambda: under() == app)
        said = self.hand.screen().headers.get("x-under")
        if said != app:
            raise Wrong(f"the picture says that what is seen is of {said}, and it is of {app}")

    def turn(self, number):
        answer = self.hand.ask("POST", "/v1/simulator", {"turn": number})
        if answer.status != 200:
            raise Wrong(f"it does not turn: {told(answer)}")
        wait(f"the turn {number}", lambda: self.hand.state()["turn"] == number)
        self.rest()

    def pad(self):
        """Where the grey rectangle of the page is."""
        x, y = middle(self.find("First button"))
        for up in range(40, 160, 20):
            found = [e for e in self.hand.at(x, y - up) if e["label"] == "Pad"]
            if found:
                return found[0]["frame"]
        raise Wrong("the pad of the page is not over its first button")


@check(simulator)
def home_and_open(sim):
    """home goes to the home screen, open brings an app to the front, and until the other has gone, it says that it is seen too"""
    sim.hand.order("/v1/button", button="home")
    sim.in_front(HOME)
    # A simulator that has just been started believes that it has a keyboard of metal, and does not bring out its own. This takes it away.
    sim.key("up")

    def seen():
        now = sim.hand.state()
        return now["app"]["id"], now["under"]["id"] if now["under"] else None

    for app, before in ((CONTACTS, None), (SETTINGS, None), (CONTACTS, SETTINGS), (SETTINGS, CONTACTS)):
        sim.hand.order("/v1/open", id=app)
        if before:
            # Either of them can be the one in front.
            wait(f"while {app} takes the place of {before}, the two are told", lambda: set(seen()) == {app, before}, 3)
        wait(f"{app} in front, and only it", lambda: seen() == (app, None), 15)
        sim.shows(None)
        sim.rest()
    return sim.hand.state()["app"]["name"]


@check(simulator)
def awake(sim):
    """an app that leaves the front can be kept from being stopped, as many times as it asks, and one that is not there cannot"""
    sim.start(REMINDERS)
    process = sim.hand.state()["app"]["pid"]
    sim.hand.order("/v1/button", button="home")
    sim.in_front(HOME)
    for _ in range(2):
        answer = sim.hand.ask("POST", "/v1/awake", {"process": process})
        if answer.status != 200 or answer.json != {}:
            raise Wrong(f"POST /v1/awake, with a process that there is: {told(answer)}")
    sim.hand.refuses(500, "failed", "POST", "/v1/awake", {"process": 2**31 - 1})


@check(simulator)
def between_two(sim):
    """while an app leaves and another comes, nothing that is asked fails, though it may take longer or its time be over"""
    # How long each question has been without an answer, each time that it gets one.
    over, wrong, late, without = threading.Event(), [], [], []

    def asks(question):
        what, since = question.partition("?")[0], time.monotonic()
        try:
            with Line(sim.hand) as line:
                while not over.is_set():
                    answer = line.ask("GET", "/v1/" + question)
                    if answer.status == 200:
                        without.append((time.monotonic() - since, what))
                        since = time.monotonic()
                    else:
                        (late if answer.status == 504 else wrong).append(f"{what}: {told(answer)}")
        except (Wrong, OSError, KeyError, ValueError) as e:
            wrong.append(f"{what}: {e or type(e).__name__}")
        without.append((time.monotonic() - since, what))

    sim.start(SETTINGS)
    threads = [threading.Thread(target=asks, args=(question,)) for question in ("state", "screen?quality=20", "at?x=200&y=400", "controls")]
    try:
        for thread in threads:
            thread.start()
        for _ in range(3):
            sim.hand.order("/v1/button", button="home")
            sim.in_front(HOME)
            sim.hand.order("/v1/open", id=SETTINGS)
            sim.in_front(SETTINGS)
            sim.hand.order("/v1/open", id=CONTACTS)
            sim.in_front(CONTACTS)
            # From its beginning, which is when it takes longest to say something.
            sim.start(SETTINGS)
    finally:
        over.set()
        for thread in threads:
            thread.join()
    if wrong:
        raise Wrong(f"{len(wrong)} fail. The first, {wrong[0]}")
    longest, what = max(without)
    if longest > 6:
        raise Wrong(f"{what} is {longest:.1f} s without an answer")
    return f"{len(without)} answers, {len(late)} more that did not come in time, and never more than {longest:.1f} s without one"


@check(simulator)
def rows(sim):
    """a row is found by its name and opens, and the button to go back goes back"""
    sim.start(SETTINGS)
    sim.tap("General")
    sim.find("About")
    sim.rest()
    sim.touch([[2, 400, 0], [330, 400, 250], [330, 400, 300]])
    sim.find("Accessibility")


@check(simulator)
def scroll(sim):
    """a list goes as far as the finger after its first 12 points, and stops there if it trembles before going up, as src/phone/scroll.rs does"""
    sim.start(SETTINGS)
    # The one of the countries, which is long enough.
    for name in ("General", "Language & Region", "Region"):
        sim.tap(name)
        sim.rest()
    # It comes up from below, and goes by itself to the one that is chosen.
    sim.find("Section index")
    time.sleep(1)
    places_in_it, worst = {}, 0

    def down():
        """How far down it is. It learns where each row is in the list, so as to know it too when none of those that were seen is left."""
        rows = {e["label"]: e["frame"][1] for e in sim.hand.controls() if e["frame"][2] > 300 and 120 < e["frame"][1] < 760}
        known = sorted(places_in_it[name] - y for name, y in rows.items() if name in places_in_it)
        if places_in_it and not known:
            raise Wrong("nothing of what was there is left")
        here = known[len(known) // 2] if known else 0
        for name, y in rows.items():
            places_in_it.setdefault(name, y + here)
        return here

    for ways in ((28,), (168,), (168,), (168,), (168,), (168,), (-408, -408), (408, 408)):
        before = down()
        sim.scroll(*ways)
        moved = down() - before
        if abs(moved - sum(ways)) > 10:
            raise Wrong(f"a finger that goes {ways} moves the list {moved:.0f}")
        worst = max(worst, abs(moved - sum(ways)))
    return f"{worst:.1f} points off at most"


@check(simulator)
def with_a_picture(sim):
    """a tab, or the icon of an app, is itself at its picture too, where iOS says that there is another one, and is given among what can be touched"""

    def is_itself(e, *points):
        x, y = middle(e)
        for right, down in points:
            there = sim.hand.at(x + right, y + down)
            if not there or there[0]["id"] != e["id"]:
                raise Wrong(f"{right}, {down} from the middle of {e['label']} there is {short(there[0]['label']) if there else 'nothing'}")

    sim.start(PHOTOS)
    # The first time it tells what is new in it, and then it opens where it was left, which can be in a photo of an album.
    for name in ("Continue", "Back", "Back"):
        if not sim.hand.controls("Library") and sim.hand.controls(name):
            sim.tap(name)
            sim.rest()
    for name in ("Collections", "Library"):
        sim.tap(name)
        chosen = lambda: next((e for e in sim.hand.controls(name) if e["role"] == "TabItem" and e["selected"]), None)
        is_itself(wait(f"{name} is the tab that is chosen", chosen), (0, 0), (0, -6), (0, -12))

    sim.hand.order("/v1/button", button="home")
    sim.in_front(HOME)
    # They are as high as wide, and more with the name under them. A widget is bigger.
    icons = [e for e in sim.hand.controls() if e["role"] == "Button" and e["frame"][2] < 100 and e["frame"][3] > 50]
    if len(icons) < 4:
        raise Wrong(f"there are only {len(icons)} icons")
    for icon in icons:
        is_itself(icon, (-24, -12), (0, -12), (24, -12), (0, 24))
    return f"{len(icons)} icons"


@check(simulator)
def something_else(sim):
    """if what has to be there is another thing, or there had to be nothing, 409, and nothing is touched"""
    sim.start(SETTINGS)
    e = sim.find("General")
    x, y = middle(e)
    finger = [[x, y, 0], [x, y, 30]]
    process, lineage = e["id"].partition(".")[0], sim.hand.at(x, y)
    # What the row is in is there too, but it is the row that would be touched.
    holds = lineage[[other["id"] for other in lineage].index(e["id"]) + 1:]
    if not holds:
        raise Wrong(f"it does not say what the row is in: {short(lineage)}")
    moved = {**e, "id": process + ".1.1", "frame": [1, 1, 50, 50]}
    # The one in that place, called so, but of another app.
    for wrong in ({**e, "label": "Camera"}, {**e, "role": "Edit"}, moved, {**e, "id": "1.1"}, None, *holds):
        sim.hand.refuses(409, "moved", "POST", "/v1/touch", {"fingers": [finger], "on": wrong})
    sim.rest()
    if sim.hand.controls("About"):
        raise Wrong("it has been touched")
    # Next to the rows, where there is nothing to touch.
    sim.touch([[4, y, 0], [4, y, 30]], on=None)
    # One that is drawn again gets another id, and is the same one if it is in the same place. Settings may have put another row over it meanwhile.
    e = sim.find("General")
    x, y = middle(e)
    sim.touch([[x, y, 0], [x, y, 30]], on={**e, "id": process + ".1.1"})
    sim.find("About")


@check(simulator)
def search(sim):
    """what is typed in the search of Settings is there, the field is called the same meanwhile, and it is erased"""
    sim.start(SETTINGS)
    sim.tap("Search")
    writes_in(sim, "Search", "abo", "ut")
    if not sim.focus("Search")["search"]:
        raise Wrong("a field to search in does not say so")


def writes_in(sim, name, *words, in_page=False):
    """Writes these words one after another in the field that is called so and has just been touched, and erases them. In a page, iOS often loses the
    keys that are pressed with `cmd`."""
    field, written = sim.focus(name), ""
    sim.rest()
    for word in words:
        sim.type(word, into=field)
        written += word
        now = sim.hand.state()["focus"]
        if not now or now["label"] != name:
            raise Wrong(f"with {written!r} in it, the field is called {now and now['label']!r}")
        wait(f"{written!r} in {name}", lambda: sim.value() == written, 2)
    hides = sim.hand.screen().headers
    if "x-cover" in hides or len(places(hides.get("x-keyboard"))) != 1:
        raise Wrong(f"with the keyboard in a field that is not secret, it says {short(hides)}")
    sim.key("backspace")
    wait("one letter less", lambda: sim.value() == written[:-1], 2)
    if not in_page:
        sim.key("a", "cmd")
        sim.key("backspace")
        wait("nothing in it", lambda: sim.value() == "", 2)
    if sim.focus(name)["secure"]:
        raise Wrong("it says that it is a password")


@check(simulator)
def fingers(sim):
    """the fingers go down where and when they are told: a double tap, one that waits and drags, two at once"""
    sim.open_page()
    x, y, w, h = sim.pad()
    page, (cx, cy) = sim.page, (x + w / 2, y + h / 2)

    def double_tap():
        page.said.clear()
        sim.touch([[cx, cy, 0], [cx, cy, 40]], [[cx, cy, 150], [cx, cy, 190]])
        downs = wait("two taps", lambda: len(page.heard("touchend")) == 2 and page.heard("touchstart"), 2)
        between, off = downs[1]["ms"] - downs[0]["ms"], max(abs(downs[0]["x"] - w / 2), abs(downs[0]["y"] - h / 2))
        # iOS can leave out the time in which no finger is down.
        if len(downs) != 2 or not 35 < between < 220 or off > 1.5:
            raise Wrong(f"a double tap comes as {len(downs)}, {between:.0f} ms apart and {off:.1f} points off")
        return f"{off:.1f} points off, {between:.0f} ms between two taps at 150"

    def drag():
        page.said.clear()
        sim.touch([[x + 20, cy, 0], [x + 20, cy, 700], [x + 220, cy, 1100], [x + 220, cy, 1200]])
        ends = wait("a drag", lambda: page.heard("touchend"), 2)
        moves = page.heard("touchmove")
        waited = moves[0]["ms"] - page.heard("touchstart")[0]["ms"] if moves else 0
        if not 600 < waited < 900 or abs(ends[0]["x"] - 220) > 2:
            raise Wrong(f"it waits {waited:.0f} ms and not 700, and ends at {ends[0]['x']:.0f} and not at 220")

    patiently(drag)
    page.said.clear()
    sim.touch([[cx - 30, cy, 0], [cx - 90, cy, 300]], [[cx + 30, cy, 0], [cx + 90, cy, 300]])
    wait("two fingers at once", lambda: [e for e in page.heard("touchstart", "touchmove") if e["fingers"] == 2], 2)
    # The last one: in a page that has just been opened, Safari sometimes zooms with it, whatever its touch-action says.
    return patiently(double_tap)


@check(simulator)
def field(sim):
    """what is typed in a field of a page gets to it, and the field is called the same meanwhile"""
    sim.open_page()
    sim.tap("Full name")
    writes_in(sim, "Full name", "Ada", " Lovelace", " " + sim.word, in_page=True)
    if sim.word not in "".join(e["value"] for e in sim.page.heard("input")):
        raise Wrong("the page has not heard of what was typed")
    here = sim.hand.state()["focus"]
    sim.hand.refuses(409, "moved", "POST", "/v1/type", {"text": "a", "into": {**here, "label": "Some notes"}})
    sim.hand.refuses(409, "moved", "GET", "/v1/value?id=1.1")
    sim.tap("Some notes")
    if not sim.focus("Some notes")["lines"]:
        raise Wrong("a field with several lines does not say so")
    if here["search"]:
        raise Wrong("a field that is not to search in says that it is")


@check(simulator)
def three_taps(sim):
    """three taps in a row in a field of a page select all that it has, and the page neither zooms nor moves"""
    sim.open_page()
    sim.tap("Full name")
    # The second does not fit in the field. After the last letter, they would only select the last word.
    for words in ("Ada Byron", " Lovelace, who had more to say here than what can be seen of it at once"):
        sim.type(words)
        sim.rest()
        field = sim.focus("Full name")
        x, y = field["frame"][0] + 12, middle(field)[1]
        sim.touch(*[[[x, y, start], [x, y, start + 40]] for start in (0, 90, 180)], on=field)
        sim.type("new")
        wait("what is typed takes the place of all", lambda: sim.value() == "new", 2)
        if sim.focus("Full name")["frame"] != field["frame"]:
            raise Wrong(f"the field was at {field['frame']}, and now it is at {sim.focus('Full name')['frame']}")


@check(simulator)
def all_or_nothing(sim):
    """`cmd+a` in a page, which loses most of its keys: either what is typed next takes the place of all, or it says that it could not"""
    sim.open_page()
    sim.tap("Some notes")
    sim.focus("Some notes")
    sim.type("one\ntwo")
    sim.rest()
    field = sim.focus("Some notes")
    said = sim.hand.ask("POST", "/v1/key", {"key": "a", "modifiers": ["cmd"], "into": field})
    if said.status == 200:
        sim.type("new")
        wait("what is typed takes the place of all", lambda: sim.value() == "new", 2)
        return "it could"
    expect(said, 422, "not_selected", "cmd+a")
    if sim.value() != "one\ntwo":
        raise Wrong(f"it could not select it, and now it is {sim.value()!r}")
    return "it could not"


@check(simulator)
def password(sim):
    """a password is neither written, nor read, nor are its keys touched, and the picture says what to cover"""
    sim.open_page()
    sim.tap("Secret word")
    sim.focus("Secret word")
    sim.rest()
    # The page can have moved while the keyboard came out.
    secret = sim.focus("Secret word")
    sim.page.said.clear()
    if not secret["secure"]:
        raise Wrong("it does not say that it is a password")
    no = (403, "secure_field", "POST")
    for body in ({"text": "a"}, {"text": "a", "into": secret}, {"text": "\n"}):
        sim.hand.refuses(*no, "/v1/type", body)
    for body in ({"key": "a"}, {"key": "backspace"}, {"key": "v", "modifiers": ["cmd"]}):
        sim.hand.refuses(*no, "/v1/key", body)
    sim.hand.refuses(403, "secure_field", "GET", "/v1/value?id=" + quote(secret["id"]))
    headers = sim.hand.screen().headers
    cover, (board, *_) = places(headers.get("x-cover")), places(headers.get("x-keyboard"))
    x, y = board[0] + board[2] / 2, board[1] + board[3] * 0.6
    if "Key" not in [e["role"] for e in sim.hand.at(x, y)]:
        raise Wrong("there are no keys in the middle of the keyboard")
    sim.hand.refuses(*no, "/v1/touch", {"fingers": [[[x, y, 0], [x, y, 30]]]})
    for what, (a, b) in {"the field": middle(secret), "the keys": (x, y)}.items():
        if not any(left <= a <= left + w and top <= b <= top + h for left, top, w, h in cover):
            raise Wrong(f"{what} at {round(a)},{round(b)} is not in what is to be covered: {headers.get('x-cover')}")
    # Out of the keyboard, everything can be touched.
    sim.tap("Full name")
    sim.focus("Full name")
    # And if a Return takes the keyboard to the password, what comes after it is not written.
    sim.hand.refuses(*no, "/v1/type", {"text": "one\ntwo"})
    sim.focus("Secret word")
    time.sleep(0.3)
    if [e["id"] for e in sim.page.heard("input") if e["id"] != "name"] or sim.page.heard("input")[-1]["value"] != "one":
        raise Wrong("something was written in the password")


@check(simulator)
def password_that_moves(sim):
    """while the page goes up to show a password over the keyboard, no picture comes with it out of what is to be covered"""
    sim.open_page()
    name, height = "Another secret", max(sim.hand.state()["size"])
    before = sim.find(name)["frame"]
    touch = threading.Thread(target=sim.tap, args=(name,))
    touch.start()
    seen, limit = [], time.monotonic() + 10
    while len(seen) < 3 and time.monotonic() < limit:
        asked = time.monotonic()
        answer = sim.hand.screen()
        if "x-cover" in answer.headers:
            seen.append((time.monotonic() - asked, answer))
    touch.join()
    if len(seen) < 3:
        raise Wrong("no picture says that there is something to cover")
    for _, answer in seen:
        left, top, right, bottom = magenta(answer.body, height)
        if not any(x <= left and y <= top and right <= x + w and bottom <= y + h for x, y, w, h in places(answer.headers["x-cover"])):
            raise Wrong(f"the password is seen from {left},{top} to {right},{bottom}, and this is what is to be covered: {answer.headers['x-cover']}")
    if sim.focus(name)["frame"][1] > before[1] - 50:
        raise Wrong("the page has not gone up, so this tells nothing")
    first, *others = [took for took, _ in seen]
    if first < 0.6 or min(others) > 0.5:
        raise Wrong(f"only the first picture has to wait until the page is still, and they take {first:.1f}, {others[0]:.1f} and {others[1]:.1f} s")
    return f"the first picture takes {first:.1f} s"


@check(simulator)
def passcode(sim):
    """a keyboard that does not say who has it, as that of the code of Screen Time, is taken for that of a password"""
    sim.start(SETTINGS)
    for name in ("Screen Time", "Manage Screen Time", "Lock Screen Time Settings"):
        for _ in range(3):
            if not sim.hand.controls(name):
                sim.scroll(408)
        sim.tap(name)
        sim.rest()
    focus = wait("the keyboard", lambda: sim.hand.state()["focus"], 3)
    if not focus["secure"] or focus["label"]:
        raise Wrong(f"this has the keyboard: {short(focus)}")
    no, (x, y) = (403, "secure_field", "POST"), middle(focus)
    sim.hand.refuses(*no, "/v1/type", {"text": "1"})
    sim.hand.refuses(*no, "/v1/key", {"key": "1"})
    sim.hand.refuses(*no, "/v1/touch", {"fingers": [[[x, y, 0], [x, y, 30]]]})
    if not any(left <= x <= left + w and top <= y <= top + h for left, top, w, h in places(sim.hand.screen().headers.get("x-cover"))):
        raise Wrong("it does not say that the keys are to be covered")
    sim.tap("Close")


@check(simulator)
def hidden(sim):
    """only who asks for the hidden ones gets what the keyboard covers, nobody what is of the keyboard, and a key for another field is not pressed"""

    def buttons(controls):
        return {e["label"] for e in controls if e["role"] == "Button"}

    sim.open_page()
    of_the_page = buttons(sim.hand.controls(hidden=1)) | {"Previous", "Next", "Done"}
    sim.tap("Full name")
    field = sim.focus("Full name")
    sim.type("ab")
    sim.rest()
    start = time.monotonic()
    seen = sim.hand.controls()
    middle_time = time.monotonic()
    whole_page = sim.hand.controls(hidden=1)
    took = [(b - a) * 1000 for a, b in ((start, middle_time), (middle_time, time.monotonic()))]
    if {e["id"] for e in seen} - {e["id"] for e in whole_page}:
        raise Wrong("there are less with the hidden ones than without them")
    if buttons(whole_page) - of_the_page:
        raise Wrong(f"it gives what is of the keyboard: {buttons(whole_page) - of_the_page}")
    if any(e["label"] == "In the evening" for e in seen) or not any(e["label"] == "In the evening" for e in whole_page):
        raise Wrong("what the keyboard covers is given as if it was seen, or is not given to who asks for it")
    if [e["label"] for e in sim.hand.controls("the evening", hidden=1)] != ["In the evening"]:
        raise Wrong("it is not found by its name among the hidden ones")
    for key in ({"key": "backspace"}, {"key": "z", "modifiers": ["cmd"]}, {"key": "return"}):
        sim.hand.refuses(409, "moved", "POST", "/v1/key", {**key, "into": {**field, "label": "Some notes"}})
    sim.hand.order("/v1/key", key="backspace", into=sim.focus("Full name"))
    wait("only the last letter is erased", lambda: sim.value() == "a", 3)
    return f"{len(seen)} in {took[0]:.0f} ms, and {len(whole_page)} with the hidden ones in {took[1]:.0f}"


@check(simulator)
def choices(sim):
    """the box and the radio buttons of a page are given as such, with which ones are on, and where a touch changes them"""
    sim.open_page()

    def is_on(name, role):
        e = sim.find(name)
        if e["role"] != role:
            raise Wrong(f"it is not a {role}: {short(e)}")
        return e["selected"]

    morning, evening = "In the morning", "In the evening"
    for name, role, other in (("By post", "CheckBox", None), (morning, "RadioButton", None), (evening, "RadioButton", morning)):
        if is_on(name, role):
            raise Wrong(f"{name} is on, and nobody has touched it")
        sim.tap(name)
        wait(f"{name} is on", lambda: is_on(name, role), 2)
        if other and is_on(other, role):
            raise Wrong(f"{other} is still on")
    sim.tap("By post")
    wait("By post is off", lambda: not is_on("By post", "CheckBox"), 2)


@check(simulator)
def one_at_a_time(sim):
    """one gesture at a time: the others wait, the questions do not, and who leaves while it waits is forgotten"""
    sim.open_page()
    x, y, w, h = sim.pad()
    first, second = middle(sim.find("First button")), middle(sim.find("Second button"))
    sim.page.said.clear()
    long = threading.Thread(target=sim.touch, args=([[x + 9, y + 9, 0], [x + 9, y + 9, 1200]],))
    after = threading.Thread(target=sim.touch, args=([[*first, 0], [*first, 30]],))
    long.start()
    time.sleep(0.2)
    with Line(sim.hand) as line:
        line.send("POST", "/v1/touch", {"fingers": [[[*second, 0], [*second, 30]]]})
        time.sleep(0.1)
    after.start()
    slowest = 0
    while long.is_alive():
        start = time.monotonic()
        sim.hand.state()
        slowest = max(slowest, (time.monotonic() - start) * 1000)
    long.join()
    after.join()
    wait("the second gesture", lambda: sim.page.heard("click"), 2)
    came = [(e["what"], e["id"]) for e in sim.page.heard("touchstart", "touchend")]
    if came != [("touchstart", "pad"), ("touchend", "pad"), ("touchstart", "first"), ("touchend", "first")]:
        raise Wrong(f"the page has got this: {came}")
    if slowest > 500:
        raise Wrong(f"meanwhile, the state takes {slowest:.0f} ms")
    return f"meanwhile, the state takes {slowest:.0f} ms at most"


@check(simulator)
def turned(sim):
    """on one side and on the other, a finger goes down where it is seen, and the picture is not turned"""
    sim.open_page()
    upright, worst = pixels(sim.hand.screen().body), 0
    try:
        for turn in (3, 4):
            sim.turn(turn)
            answer = sim.hand.screen()
            if answer.headers["x-turn"] != str(turn) or pixels(answer.body) != upright:
                raise Wrong(f"with the turn {turn}, it says {answer.headers['x-turn']}, and the picture is of {pixels(answer.body)}")
            x, y, _, _ = sim.pad()
            sim.page.said.clear()
            sim.touch([[x + 40, y + 30, 0], [x + 40, y + 30, 30]])
            there = wait("the finger", lambda: sim.page.heard("touchstart"), 2)[0]
            worst = max(worst, abs(there["x"] - 40), abs(there["y"] - 30))
            if worst > 1.5:
                raise Wrong(f"with the turn {turn}, it goes down at {there['x']:.0f}, {there['y']:.0f} of the pad, and not at 40, 30")
            sim.tap("First button")
            wait("the button", lambda: [e for e in sim.page.heard("click") if e["id"] == "first"], 2)
    finally:
        sim.turn(1)
    return f"{worst:.1f} points off"


@check(simulator)
def of_another_app(sim):
    """what another app shows in the one in front, as the one to choose a photo, is given and is touched"""
    sim.open_page()
    sim.tap("Your photo")
    sim.tap("Photo Library")
    # Until the other app has come, Safari shows a Cancel of its own that does nothing. And then the sheet is still going up.
    sim.find("Collections", 20)
    sim.rest()
    sim.tap("Cancel")
    sim.find("First button")


@check(simulator)
def address(sim):
    """the bar of Safari is called the same while it is written in, and Return goes there"""
    sim.open_page()
    sim.tap("Address")
    writes_in(sim, "Address", "127.0.0.1:", str(sim.page.server_port))
    sim.type(sim.page.address + "another\n")
    wait("the other page", lambda: "/another" in sim.page.asked)


@check(simulator)
def contact(sim):
    """the field for the name of a contact is called the same while it is written in"""
    sim.start(CONTACTS)
    sim.tap("Add")
    sim.tap("First name")
    writes_in(sim, "First name", "Ada", " Lovelace")
    sim.tap("close")


@check(simulator)
def reminder(sim):
    """a menu that opens over the keyboard of a reminder is no password, and when it closes the title has the keyboard again"""
    sim.start(REMINDERS)
    sim.tap("New Reminder")
    title = sim.focus("Title")
    sim.type("buy", into=title)
    sim.tap("Date & Time")
    sim.find("Tomorrow")

    def still(seconds):
        """Whether the title has the keyboard all this time, and there is nothing to cover."""
        limit = time.monotonic() + seconds
        while time.monotonic() < limit:
            focus, headers = sim.hand.state()["focus"], sim.hand.screen().headers
            if not focus or focus["id"] != title["id"] or "x-cover" in headers:
                raise Wrong(f"{short(focus)} has the keyboard, and {headers.get('x-cover') or 'nothing'} is to be covered")

    still(1.5)
    sim.tap("Tomorrow")
    still(1.5)
    sim.type(" milk", into=title)
    if sim.value() != "buy milk":
        raise Wrong(f"what is typed then does not get to the title: {sim.value()!r}")
    sim.tap("Cancel")
    sim.tap("Discard Changes")


@check(simulator)
def notice(sim):
    """with a notice of the system on top, it is the home screen that is in front, its buttons are given, and the app that is behind too"""
    sim.simctl("privacy", sim.id, "reset", "location", MAPS)
    sim.simctl("launch", "--terminate-running-process", sim.id, MAPS, "-AppleLanguages", "(en)")
    sim.find("Allow Once", 15)
    try:
        sim.in_front(HOME)
        names = wait("the buttons of the notice", lambda: [e["label"] for e in sim.hand.controls()])
        if len(names) > 6:
            raise Wrong(f"it also gives what is behind it: {names}")
        sim.shows(MAPS)
    finally:
        # Nothing else can be looked at while it is there.
        sim.tap("Don\u2019t Allow")
    sim.in_front(MAPS)
    sim.shows(None)
    return ", ".join(names)


@check(simulator)
def switcher(sim):
    """with the apps switcher open, it says that nobody knows of which app is what is seen, and at the home screen, that there is none"""
    sim.start(SETTINGS)
    sim.touch([[201, 872, 0], [201, 520, 400], [201, 520, 1300]])
    sim.shows("*")
    # It gives its place to the app that was in front.
    sim.hand.order("/v1/button", button="home")
    sim.shows(None)


@check(simulator)
def locked(sim):
    """locked, it is neither looked at nor touched: 423"""
    sim.start(SETTINGS)
    if sim.hand.ask("POST", "/v1/simulator", {"press": "lock"}).status != 200:
        raise Wrong("its side button cannot be pressed")
    start = time.monotonic()
    wait("it says that it is locked", lambda: sim.hand.state()["locked"])
    took = time.monotonic() - start
    try:
        for question in ("screen", "at?x=9&y=9", "controls", "value?id=1.1"):
            sim.hand.refuses(423, "locked", "GET", "/v1/" + question)
        finger = [[200, 400, 0], [200, 400, 30]]
        orders = {"touch": {"fingers": [finger]}, "type": {"text": "a"}, "key": {"key": "a"}, "button": {"button": "home"}, "open": {"id": MAPS}}
        for order, body in orders.items():
            sim.hand.refuses(423, "locked", "POST", "/v1/" + order, body)
    finally:
        sim.unlock()
    return f"it knows after {took:.1f} s"


def close_page(sim):
    """The page, wherever it is open: each tab is a card with its title and a button to close it."""
    sim.start(SAFARI)
    sim.tap("Tabs", seconds=10)

    def cards():
        return [e for e in sim.hand.controls("phone/check.py") if e["role"] == "TabItem"]

    wait("the page is among the tabs", cards)
    for _ in range(10):
        sim.rest()
        if not cards():
            return
        x, y, w, h = cards()[0]["frame"]
        for button in sim.hand.controls("Close"):
            bx, by = middle(button)
            if x < bx < x + w and y < by < y + h:
                sim.touch([[bx, by, 0], [bx, by, 30]], on=button)
    raise Wrong("the page does not close")


@check(simulator)
def as_it_was(sim):
    """it ends upright, at the home screen, with nothing half written and without this page in Safari"""
    now = sim.hand.state()
    if now["locked"]:
        sim.unlock()
    if now["turn"] != 1:
        sim.turn(1)
    if sim.has_page:
        close_page(sim)
    # What they had half done goes with them.
    for app in (SAFARI, SETTINGS, PHOTOS, CONTACTS, MAPS, REMINDERS):
        subprocess.run(["xcrun", "simctl", "terminate", sim.id, app], capture_output=True, timeout=60)
    sim.hand.order("/v1/button", button="home")
    sim.in_front(HOME)


@check(simulator)
def nothing_stays(sim):
    """of all this, neither pictures nor videos stay in the phone, nor what was typed or the token in its log"""
    more = sim.files() - sim.kept
    if more:
        raise Wrong(f"XCTest has left {more} files")

    def log(start, *end):
        at = [part for name, when in zip(("--start", "--end"), (start, *end)) for part in (name, time.strftime("%F %T", time.localtime(when)))]
        return sim.simctl("spawn", sim.id, "log", "show", *at, "--style", "compact", "--info", "--debug").splitlines()

    # The token could be there since the hand was started, which was as soon as its link was written. What starts it in a simulator writes the
    # environment that it gives to it, in lines that are only of that: it cannot be avoided, and who reads that log can read the link as well.
    lines, first = log(sim.start_time), log(sim.hand.written - 1, sim.hand.written + 60)
    if any(sim.hand.token in line and "SKYDIVE_TOKEN" not in line for line in lines + first):
        raise Wrong("the token is in the log")
    # The daemon of XCTest writes what it is asked for, and there is no way of asking anybody else.
    if any(sim.word in line and "for privileged AX value slot attributes" not in line for line in lines):
        raise Wrong("what was typed is in the log")
    return f"{len(lines) + len(first)} lines of the log looked at"


# MARK: To begin


def run(checks, on):
    """How many of them are not so."""
    failed = 0
    for one in checks:
        what = one.__doc__.splitlines()[0]
        try:
            more = one(on)
            print(f"ok    {what}" + (f" ({more})" if more else ""), flush=True)
        except (Wrong, OSError, KeyError, ValueError, subprocess.SubprocessError) as e:
            failed += 1
            print(f"FAIL  {what}: {e or type(e).__name__}", flush=True)
    return failed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--link", metavar="FILE", required=True, help="the one that phone/ios/start writes")
    parser.add_argument("--simulator", action="store_true", help="drive its apps too")
    parser.add_argument("--answers", action="store_true", help="only whether it answers")
    words = parser.parse_args()
    try:
        with open(words.link, encoding="utf-8") as file:
            hand = Hand(json.load(file))
            hand.written = os.fstat(file.fileno()).st_mtime
        # Of itself: about the phone it can be that the system does not answer.
        hand.get("/v1/hello")
        if words.answers:
            return
        now = hand.state()
    except (Wrong, OSError, KeyError, ValueError) as e:
        sys.exit(f"the hand does not answer: {e or type(e).__name__}")
    if now["locked"]:
        sys.exit("the phone is locked: only a person can unlock it, and until then there is nothing to look at")
    start = time.monotonic()
    hand.quiet = Quiet(hand)
    failed = run(contract, hand)
    if words.simulator:
        try:
            if hand.place != "local" or not hand.device or not hand.get("/v1/hello")["simulator"]:
                raise Wrong("this is not the link of a simulator")
            sim = Simulator(hand)
        except (Wrong, OSError, subprocess.SubprocessError) as e:
            sys.exit(f"the simulator cannot be driven from here: {e}")
        failed += run(simulator, sim)
    failed += run(ending, hand)
    print(f"{f'{failed} of them are not so' if failed else 'all of it is so'}, in {time.monotonic() - start:.0f} s")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
