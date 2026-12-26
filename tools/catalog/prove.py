"""Tests the recipes that come with the app, with the real model: the same request with the recipe and without it, each time
from zero. One goes out when it works three times out of three and is better than having none. See README.md.

    python3 tools/catalog/prove.py --app APP --browser CHROME --key-file KEY --write                the ones that go out
    python3 tools/catalog/prove.py … --pending --only slack-message                                 one that waits
"""

import argparse
import concurrent.futures
import contextlib
import ctypes
import datetime
import functools
import hashlib
import http.client
import json
import os
import pathlib
import plistlib
import queue
import re
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

from browser import APART, LOCAL, ROBOT, TO_OPEN, Browser, preference, taken, visited

HERE = pathlib.Path(__file__).resolve().parent
CATALOG = HERE.parent.parent / "src/core/memory/catalog.json"
PENDING = HERE / "pending.json"
TASKS = HERE / "tasks.json"
REPLICAS = HERE / "replicas"
NAME = "skydive-for-all"
SYSTEMS = ("windows", "mac", "linux")
SYSTEM = {"win32": "windows", "darwin": "mac"}.get(sys.platform, "linux")
MODEL = "gpt-6.1-terra"
#: How many times it has to work, and how many are needed without it to compare.
ENOUGH = 3
#: The size of the screen in which they are tested on Linux.
SCREEN = (1920, 1080)
#: More requests than any of these tasks needs: a run that gets lost does not go on forever.
MOST_REQUESTS = 14
#: In USD, what a run usually costs, and the most that it may: more than any of them has.
USUALLY, A_RUN = 0.01, 0.05
#: What each tier costs of what the app counts, which is always at the prices of the fast one and of `MODEL`.
SHARE = {"standard": 0.5, "fast": 1}
#: The most that the app counts for one request. It looks at what it has spent before each one, and not at what that one costs.
A_REQUEST = 0.01
#: The seconds between opening the pages and asking, if the task does not say others.
WARM = 2
#: How long what the app did may take to be seen in the page.
TO_SETTLE = 5
#: How long Windows may take to let go of the files of a program that has just closed.
TO_LET_GO = 10
#: What a recipe can have, in the order in which it is written, what a task can, and each of its checks: README.md says what
#: they are.
OF_A_RECIPE = ("id", "replaces", "name", "systems", "not_on", "many", "sends", "when", "said", "not", "app", "steps", "avoid", "tested",
               "sources", "why", "proof")
OF_A_TASK = {"say", "start", "warm", "replicas", "check", "programs", "before", "after"}
OF_A_CHECK = {"url", "js", "site", "file", "answer", "preference", "is", "not_visited", "run", "gives"}
#: The lists of what this computer has: the ones of --set are added to the ones of `guard`. With any other setting, it is
#: another test.
OF_THE_PLACE = {"ignored_overlays", "blocked_keys", "blocked_apps"}
#: What this program decides in each run: the money, what of the screen goes to the model, and whether there are recipes.
ITS_OWN = {"port", "language", "model", "budget_usd", "max_steps", "tier", "companion", "only_esc_stops", "catalog", "only_new_windows",
           "allowed_apps", "browser_profile"}
#: Why the app stops when the recipe has nothing to do with it. And, whatever the reason, when somebody took over.
NOT_ITS_FAULT = {"modelFailed", "budgetSpent", "foreignScreen", "sessionLocked", "cancelledByUser"}
#: The months in the languages of the tasks. What a page shows of one, however short, begins with its first three letters, or
#: with four of the French June and July.
MONTHS = {
    "es": "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
    "en": "January February March April May June July August September October November December",
    "fr": "janvier février mars avril mai juin juillet août septembre octobre novembre décembre",
}
#: How a page says how large the screen is.
SIZE = "[screen.width, screen.height].map(n => Math.round(n * devicePixelRatio)).join('x')"
#: What OpenAI answers when it is no use to go on.
NO_MORE = {"rate_limited", "quota_exceeded", "unauthorized"}
#: The shortcuts that would bring something of whoever has the computer to the front: other windows, and the ones to open, to
#: save and to print, which show the folders and the printers.
OTHER_WINDOWS = {
    "windows": "win, alt+tab, alt+shift+tab, ctrl+alt+tab, alt+esc, ctrl+esc, ctrl+shift+esc, ctrl+o, ctrl+s, ctrl+p",
    "mac": "cmd+tab, cmd+shift+tab, cmd+space, cmd+h, ctrl+up, ctrl+down, cmd+o, cmd+s, cmd+p",
}
#: Where macOS has the programs; the same ones as in `src/mac/desktop.rs`.
MAC_FOLDERS = ["/Applications", "/System/Applications", "/System/Applications/Utilities", "/System/Library/CoreServices",
               "~/Applications"]
#: What is always on the screen of a Mac and shows nothing of anybody, as macOS calls it in English and in Spanish.
MAC_OVERLAYS = "Window Server, Dock, Control Center, Centro de control, Spotlight, TextInputMenuAgent, SystemUIServer"


class NotRun(Exception):
    """What happened says nothing about the recipe."""


class Shut(NotRun):
    """Its site does not let this browser in."""


# The files.


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def written(value):
    """As somebody would write it: what fits goes in one line, so that the changes can be read."""

    def lay(value, indent, before):
        flat = json.dumps(value, ensure_ascii=False)
        if len(before) + len(flat) < 119 - indent or not isinstance(value, (dict, list)) or not value:
            return flat
        inner = " " * (indent + 1)
        if isinstance(value, dict):
            keys = [f"{json.dumps(k, ensure_ascii=False)}: " for k in value]
            parts = [k + lay(v, indent + 1, k) for k, v in zip(keys, value.values())]
        else:
            parts = [lay(v, indent + 1, "") for v in value]
        opened, closed = "{}" if isinstance(value, dict) else "[]"
        return f"{opened}\n{inner}" + f",\n{inner}".join(parts) + f"\n{' ' * indent}{closed}"

    return lay(value, 0, "") + "\n"


def save(path, value):
    path.write_text(written(value), encoding="utf-8", newline="\n")


def lines_of(path):
    """What a file with a JSON in each line says. The last one can be cut."""
    said = []
    for line in path.read_text(encoding="utf-8", errors="replace").split("\n") if path.exists() else []:
        with contextlib.suppress(ValueError):
            said.append(json.loads(line))
    return said


def tasks_of(system):
    """The tasks, each one with what is different in it on that system."""
    return {name: {**{k: v for k, v in task.items() if k != "on"}, **task.get("on", {}).get(system, {})}
            for name, task in load(TASKS).items()}


# Whether a recipe goes out.


def mark(recipe, task):
    """What was tested: with other steps, another task or another replica, the runs of before say nothing. Without a recipe,
    only the task."""
    tested = [(recipe or {}).get(k) for k in ("when", "app", "steps", "avoid")] + [task]
    pages = [(REPLICAS / file).read_text(encoding="utf-8") for file in sorted(set(task.get("replicas", {}).values()))]
    return hashlib.sha256(json.dumps([tested, pages], sort_keys=True).encode()).hexdigest()[:12]


def summary(runs):
    """The requests and the seconds are the ones in the middle of those that went well."""
    good = [r for r in runs if r["ok"]]

    def middle(name):
        values = [r[name] for r in good or runs if r[name] is not None]
        return round(statistics.median(values), 2) if values else 0.0

    return {"runs": len(runs), "wins": len(good), "requests": middle("requests"), "seconds": middle("seconds")}


def better(with_it, without):
    """The rule of the catalog; the same one as in `src/core/memory/catalog.rs`."""
    return (
        with_it["runs"] >= ENOUGH
        and with_it["wins"] == with_it["runs"]
        and without["runs"] >= ENOUGH
        and (
            without["wins"] < without["runs"]
            or with_it["requests"] <= without["requests"] - 1
            or (with_it["requests"] <= without["requests"] and with_it["seconds"] <= without["seconds"] * 0.85)
        )
    )


def same(record, where, but=()):
    """Whether a run or a proof is of there: the system, the model and whatever else makes it another test."""
    return all(record.get(k) == where.get(k) for k in ("system", "model", "tier", "set") if k not in but)


def known(recipe, task, where):
    """What it takes without the recipe, as it was measured when it was proven: to do it again for each version would cost
    double. None, if the task was another. First, the one of this system; in another, the pages and the model are the same."""
    proofs = [p for p in recipe.get("proof", []) if p.get("task") == mark(None, task) and same(p, where, but=("system",))]
    for proof in sorted(proofs, key=lambda p: same(p, where), reverse=True):
        return proof["without"] if same(proof, where) else {"system": proof["system"], **proof["without"]}
    return None


def verdict(recipe, task, runs, where):
    """The proof of a recipe and its figures, or None and why there is none; and whether there are enough runs to say so. Every
    run of these steps counts, also the ones that failed. `where`: the system, the model and the rest that has to be the
    same."""

    def of(marked):
        return [r for r in runs if r["mark"] == marked and r["end"] != "not run" and same(r, where)]

    with_it = of(mark(recipe, task))
    # One that nobody could tell says nothing of having none, until somebody looks at its picture.
    ours, now = summary(with_it), summary([r for r in of(mark(None, task)) if r["ok"] or not r.get("same")])
    without = now if now["runs"] >= ENOUGH else known(recipe, task, where) or now
    enough = ours["runs"] >= ENOUGH
    missed = [r["text"] for r in with_it if recipe["name"] not in r["given"]]
    turns = {r["turn"] % len(task["say"]) for r in with_it}
    not_asked = [say["text"] for n, say in enumerate(task["say"]) if n not in turns]
    figures = (f"{ours['requests']} requests and {ours['seconds']} s with it, "
               f"{without['requests']} and {without['seconds']} without ({without['wins']} of {without['runs']})")
    if missed:
        return None, f"it is not found by «{missed[0]}»", enough
    if ours["wins"] < ours["runs"]:
        return None, f"it works {ours['wins']} of {ours['runs']} times: {figures}", enough
    if not enough:
        return None, f"tested {ours['runs']} times with it, and it takes {ENOUGH}", False
    if not_asked:
        return None, f"not tested yet with «{not_asked[0]}»", False
    if without["runs"] < ENOUGH:
        return None, f"tested {without['runs']} times without it, and it takes {ENOUGH}", False
    # The seconds of another day, or of another computer, cannot be compared. On another system, without it, it may also take
    # more requests.
    if not better(ours, without if without is now else {**without, "seconds": 0}):
        if "system" in without or (without is not now and ours["requests"] <= without["requests"]):
            return None, f"to know whether it is better, --arms with,without: {figures}", False
        return None, f"no better than having none: {figures}", True
    last = with_it[-1]
    marks = {"recipe": mark(recipe, task), "task": mark(None, task), **({"missing": task["missing"]} if "missing" in task else {})}
    proof = {**where, "app": last["app"], "date": last["date"], **marks, "with": ours, "without": without}
    return proof, figures, True


def settle(catalog, pending, name, system, proof, why):
    """Writes down what came out. A recipe that is proven goes into the catalog, with a number that nobody had, and is given
    where it has not failed. One without any proof waits, with the reason."""
    shipped = any(r["name"] == name for r in catalog["recipes"])
    recipes = (catalog if shipped else pending)["recipes"]
    at = next(i for i, r in enumerate(recipes) if r["name"] == name)
    recipe = {k: v for k, v in recipes[at].items() if k != "why"}
    proofs = [p for p in recipe.pop("proof", []) if p["system"] != system] + ([proof] if proof else [])
    not_on = {k: v for k, v in recipe.pop("not_on", {}).items() if k != system}
    # Where there is only one system, `why` already says it.
    if not proof and len(SYSTEMS) > 1:
        not_on[system] = why
    was = set(recipe.pop("systems", None) or SYSTEMS) | {system}
    given = {s for s in was if s not in not_on} or was
    recipe.update({"systems": [s for s in SYSTEMS if s in given]} if given != set(SYSTEMS) else {},
                  **{"not_on": not_on} if not_on else {}, **{"proof": proofs} if proofs else {"why": why})
    if proofs and "id" not in recipe:
        recipe["id"] = f"f{catalog['next']}"
        catalog["next"] += 1
    recipe = {k: recipe[k] for k in sorted(recipe, key=OF_A_RECIPE.index)}
    if bool(proofs) == shipped:
        recipes[at] = recipe
    else:
        recipes.pop(at)
        (catalog if proofs else pending)["recipes"].append(recipe)


def write(came_out, tasks):
    """Puts what came out in the files as they are now: somebody may have changed them since this program began."""
    catalog, pending = load(CATALOG), load(PENDING)
    now = {r["name"]: r for r in catalog["recipes"] + pending["recipes"]}
    for recipe, proof, why in came_out:
        name = recipe["name"]
        if name in now and mark(now[name], tasks[name]) == mark(recipe, tasks[name]):
            settle(catalog, pending, name, SYSTEM, proof, why)
        else:
            print(f"not written: {name} has changed since it was tested")
    save(CATALOG, catalog)
    save(PENDING, pending)


# What it takes to run one.


class Desk:
    """A screen for one run, on Linux: a sway without a monitor. Nobody sees it, and it does not see anybody. What the model
    left open in it ends with it."""

    def __init__(self, folder, size):
        # The name of a socket has to fit in 108 bytes, and the one of the work folder can be long.
        self.sockets = tempfile.TemporaryDirectory(prefix="prove-")
        run = pathlib.Path(self.sockets.name)
        config = folder / "sway.config"
        config.write_text(f"output HEADLESS-1 resolution {size[0]}x{size[1]} position 0 0\n"
                          "default_border none\nfocus_follows_mouse no\n")
        others = ("WAYLAND_DISPLAY", "DISPLAY", "SWAYSOCK", "HYPRLAND_INSTANCE_SIGNATURE", "DBUS_SESSION_BUS_ADDRESS")
        env = {k: v for k, v in os.environ.items() if k not in others}
        env.update(XDG_RUNTIME_DIR=str(run), PULSE_SERVER="unix:/nonexistent/pulse", XDG_CURRENT_DESKTOP="sway")
        alone = dict(env, WLR_BACKENDS="headless", WLR_RENDERER="pixman", WLR_LIBINPUT_NO_DEVICES="1")
        with open(folder / "sway.log", "w") as log:
            self.process = subprocess.Popen(["sway", "-c", str(config)], env=alone, stdout=log, stderr=log, **APART)

        def doors():
            screen = next((p for p in run.glob("wayland-*") if p.is_socket()), None)
            control = next(run.glob("sway-ipc.*.sock"), None)
            return screen and control and {"WAYLAND_DISPLAY": str(screen), "SWAYSOCK": str(control)}

        if not (found := once_open(self.process, doors)):
            self.close()
            raise NotRun(f"sway did not start: see {folder / 'sway.log'}")
        self.env = {**env, **found}
        self.flags = ["--ozone-platform=wayland"]

    def programs(self, folder, browser, profile):
        """The only program that is installed in this desk is the browser of the test."""
        entry = folder / "data" / "applications" / "google-chrome.desktop"
        entry.parent.mkdir(parents=True)
        started = shlex.join([browser, f"--user-data-dir={profile}", *self.flags]).replace("%", "%%")
        entry.write_text(f"[Desktop Entry]\nType=Application\nName=Google Chrome\nExec={started} %U\n"
                         "Categories=Network;WebBrowser;\n", encoding="utf-8")
        return dict(self.env, XDG_DATA_HOME=str(folder / "data"), XDG_DATA_DIRS=str(folder / "none"))

    def close(self):
        self.process.terminate()
        ended(self.process, 10)
        self.sockets.cleanup()


class Here:
    """Windows and macOS: the screen of whoever runs the tests, with the programs that are installed."""

    env = None
    # In front of the desktop, with the names of the files that somebody has in it.
    flags = ("--start-maximized",)

    def programs(self, folder, browser, profile):
        return dict(os.environ, XDG_DATA_HOME=str(folder / "data"))

    def close(self):
        pass


def once_open(process, ready):
    """What `ready` gives as soon as it gives something, unless that program closes or takes too long: a computer that is
    busy, or that looks into each new program, needs its time to open one."""
    until = time.monotonic() + TO_OPEN
    while not (found := ready()) and process.poll() is None and time.monotonic() < until:
        time.sleep(0.1)
    return found


def ended(process, seconds):
    """Waits for a program to end, and does not wait forever."""
    try:
        process.wait(seconds)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(seconds)


def emptied(folder):
    """That folder, without anything of the run before."""
    until = time.monotonic() + TO_LET_GO
    while folder.exists():
        try:
            shutil.rmtree(folder)
        except OSError:
            if time.monotonic() > until:
                raise
            time.sleep(0.2)
    folder.mkdir(parents=True)


def guard(system, browser, profile, installed):
    """The settings for the computer of somebody: the screen goes to the model only while all that is on it was opened by
    the test, and no other program is opened or brought to the front."""
    program = pathlib.PureWindowsPath(browser).stem if system == "windows" else bundle(pathlib.Path(browser).parents[2])
    if not program:
        raise NotRun(f"{browser} is not the executable of an app")
    return {
        "only_new_windows": "yes",
        "allowed_apps": program,
        "browser_profile": str(profile),
        # Also the browser, as the menu opens it: with the accounts of whoever is there. The one of the test is told apart by
        # the name of its executable.
        "blocked_apps": ", ".join(sorted({name.lower() for name in installed} - {program.lower()})),
        "blocked_keys": OTHER_WINDOWS[system],
        **({"ignored_overlays": MAC_OVERLAYS} if system == "mac" else {}),
    }


def bundle(app):
    """The identifier of an app of macOS, or nothing if it has none."""
    try:
        return plistlib.loads((app / "Contents" / "Info.plist").read_bytes()).get("CFBundleIdentifier", "")
    except (OSError, ValueError, plistlib.InvalidFileException):
        return ""


def installed(system):
    """The names by which the app would find the programs of this computer, for none of them to be opened."""
    if system == "windows":
        ask = ("$ErrorActionPreference = 'Stop'; [Console]::OutputEncoding = [Text.Encoding]::UTF8; (Get-StartApps).Name; "
               "(Get-Process | Where-Object MainWindowTitle).ProcessName")
        names = command(["powershell", "-NoProfile", "-Command", ask], must=True).split("\n")
    else:
        apps = [app for folder in MAC_FOLDERS for app in pathlib.Path(folder).expanduser().glob("*.app")]
        apps += map(pathlib.Path, re.findall(r"^(/.*?\.app)/Contents/MacOS/", command(["ps", "-axo", "comm="]), re.M))
        names = [name for app in apps for name in (app.stem, bundle(app))]
    names = {name.strip() for name in names} - {""}
    # In a setting, a comma ends a name and a # begins a comment.
    if odd := {name for name in names if re.search("[,#]", name)}:
        print(f"because of its name, it could be opened: {'; '.join(sorted(odd))}")
    if not names - odd:
        raise NotRun("the programs of this computer could not be listed")
    return sorted(names - odd)


def not_permitted():
    """What macOS does not let this terminal do, nor what it opens. The app asks for what it misses, and it begins by taking it
    away from the one that is installed."""
    system = ctypes.CDLL("/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices")
    asked = {"Accessibility": system.AXIsProcessTrusted, "Screen Recording": system.CGPreflightScreenCaptureAccess}
    for question in asked.values():
        question.restype = ctypes.c_bool
    return [name for name, question in asked.items() if not question()]


def build_of(app):
    """Which app it is: two with the same version can be different."""
    return hashlib.sha256(app.read_bytes()).hexdigest()[:12]


def data_of(folder):
    """Where the app has its data when a test opens it in that folder. On Windows, they are next to the program."""
    return folder / "app" / "data" if SYSTEM == "windows" else folder / "data" / NAME


def log_of(data):
    return [event for file in sorted((data / "logs").glob("*.jsonl")) for event in lines_of(file)]


def spent(data):
    """In USD, at the prices of the fast tier: the app does not count with others."""
    return sum(line.get("usd") or 0 for line in lines_of(data / "spend.jsonl"))


class App:
    """The app, with a data folder of its own, for one task. `told`: how it is opened. Usually, without its settings in front, as
    when it starts with the computer."""

    def __init__(self, program, folder, settings, env, key, told=("--background",)):
        self.data = data_of(folder)
        self.data.mkdir(parents=True, mode=0o700)
        if SYSTEM == "windows":
            program = shutil.copy2(program, self.data.parent)
        (self.data / f"{NAME}.conf").write_text("".join(f"{k} = {v}\n" for k, v in settings.items()), encoding="utf-8")
        self.url = f"http://127.0.0.1:{settings['port']}"
        if taken(settings["port"]):
            raise NotRun(f"the app did not start: somebody is on its port, {settings['port']}")
        env = dict(env, SKYDIVE_CATALOG=str(folder / "recipes.json"))
        if key:
            env["OPENAI_API_KEY"] = key
        with open(folder / "app.log", "w") as log:
            self.process = subprocess.Popen([str(program), *told], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, **APART)
        try:
            if once_open(self.process, self._answers):
                return
            late = f" in {TO_OPEN} s" if self.process.poll() is None else ""
            said = (folder / "app.log").read_text(errors="replace").strip()
            # It goes on without its port, and only writes it down.
            said = said or next((e["error"] for e in log_of(self.data) if e.get("event") == "entry_failed"), "")
            raise NotRun(f"the app did not start{late}: {said or 'is it already open?'}")
        except BaseException:
            # Not asked to quit: one that did not open does not listen. Also with Ctrl+C: nobody else can close it.
            self.process.kill()
            ended(self.process, 8)
            raise

    def _answers(self):
        # Any connection of the computer can have its port by now: the app takes another one, and writes it down.
        with contextlib.suppress(OSError, ValueError):
            self.url = f"http://127.0.0.1:{int((self.data / 'port').read_text(encoding='utf-8'))}"
        with contextlib.suppress(OSError, ValueError):
            return self.call("GET", "/status").get("ok")

    def ask(self, method, path, body=None, seconds=10):
        token = (self.data / "token").read_text(encoding="utf-8").strip()
        request = urllib.request.Request(
            self.url + path, None if body is None else json.dumps(body).encode(),
            {"Authorization": f"Bearer {token}", "Content-Type": "application/json"}, method=method)
        try:
            with LOCAL.open(request, timeout=seconds) as answer:
                return answer.read()
        except urllib.error.HTTPError as e:
            return e.read()

    def call(self, *request, **more):
        return json.loads(self.ask(*request, **more) or b"{}")

    def close(self):
        with contextlib.suppress(OSError, ValueError):
            self.call("POST", "/quit")
        ended(self.process, 8)


# Whether what was asked for is done.


def fill(value, words):
    """`{expect}` and the like, in any text of a check."""
    if isinstance(value, str):
        for name, word in words.items():
            value = value.replace("{" + name + "}", str(word))
        return value
    if isinstance(value, dict):
        return {k: fill(v, words) for k, v in value.items()}
    if isinstance(value, list):
        return [fill(v, words) for v in value]
    return value


def next_month(language):
    """`{month}`, `{mon}` and `{year}`: a task with a date of its own would ask some day for one that has gone by."""
    after = datetime.date.today().replace(day=1) + datetime.timedelta(days=31)
    months = MONTHS[language.split("-")[0]].split()
    month = months[after.month - 1]
    short = next(month[:n] for n in (3, 4) if sum(other.startswith(month[:n]) for other in months) == 1)
    return {"month": month, "mon": short, "year": after.year}


def asked(task, turn):
    """How a task is asked for that time, and what has to be done and looked at with that sentence."""
    say = task["say"][turn % len(task["say"])]
    words = {"system": SYSTEM, **say, **next_month(say["in"])}
    return fill(say, words), {part: fill(task.get(part, []), words) for part in ("before", "check", "after")}


def holds(check, browser, note):
    """Whether what a check asks for is so, with everything still open. All of its parts have to be."""
    if "url" in check and not any(re.search(check["url"], url) for url in browser.urls()):
        return False
    if "js" in check and browser.evaluate(check["js"], check.get("site")) is not True:
        return False
    if "answer" in check and not re.search(check["answer"], note):
        return False
    if "file" in check and not list(browser.downloads.glob(check["file"])):
        return False
    return "run" not in check or re.search(check["gives"], command(check["run"])) is not None


def holds_after(check, profile):
    """The parts that a browser only writes down when it closes."""
    if "preference" in check and preference(profile, check["preference"]) != check["is"]:
        return False
    return "not_visited" not in check or not any(check["not_visited"] in url for url in visited(profile))


def let_in(browser):
    """What a site shows to a robot has nothing to do with the recipe."""
    if seen(lambda: browser.evaluate(ROBOT), None)[0] is True:
        raise Shut("the site takes this browser for a robot, and shows nothing else: try it another day")


def seen(look, otherwise):
    """What there is in the browser, and what went wrong with it: the model may have closed it."""
    try:
        return look(), None
    except (OSError, RuntimeError, ValueError) as e:
        return otherwise, f"{type(e).__name__}: {e}"


def settled(look):
    """What there is as soon as it is what was asked for, or in the end: a page takes a while to change. `look` gives whether it
    is, and what went wrong."""
    until = time.monotonic() + TO_SETTLE
    while not (found := look())[0] and time.monotonic() < until:
        time.sleep(0.25)
    return found


def command(line, must=False):
    """What a program of the system says. With `must`, it has to go well."""
    try:
        done = subprocess.run(line, capture_output=True, encoding="utf-8", errors="replace", timeout=60, check=False)
    except (OSError, subprocess.SubprocessError) as e:
        raise NotRun(f"{line[0]}: {e}") from e
    said = (done.stdout + done.stderr).strip()
    if must and done.returncode:
        raise NotRun(f"{line[0]}: {said or done.returncode}")
    return said


def figures(events, names):
    """What the log of the app tells about a run. `names`: the ones of the recipes, by the number that the app gave them."""
    first = {e.get("event"): e for e in reversed(events)}
    started, ended = first.get("task_started"), first.get("task_ended")
    found = [number for e in events if e.get("event") == "recipes_searched" for number in e.get("found", [])]
    return {
        "app": first.get("session_started", {}).get("version", "?"),
        "requests": sum(1 for e in events if e.get("event") == "request_sent"),
        "seconds": round((ended["t_ms"] - started["t_ms"]) / 1000, 2) if started and ended else None,
        "given": [names.get(number, number) for number in found],
    }


class Bench:
    """Runs them, one after another in each lane, while there is money for the next one and nothing stops it."""

    def __init__(self, args, recipes, tasks, record):
        self.args, self.recipes, self.tasks, self.record = args, recipes, tasks, record
        self.key = None if args.simulated else own_key(args.key_file)
        self.spent, self.running, self.spoiled, self.stop, self.cut = 0.0, 0, 0, None, False
        self.turn = threading.Condition()
        #: The apps that are doing their task now, and the recipes whose site does not let this browser in.
        self.busy, self.shut = set(), set()
        self.lanes = queue.Queue()
        for n in range(args.lanes):
            # By its port: two of these programs with other ports can share the work folder.
            self.lanes.put((args.work / f"lane{args.port + n}", args.port + n, args.port + args.lanes + n))

    @functools.cached_property
    def build(self):
        return build_of(self.args.app)

    @functools.cached_property
    def installed(self):
        return installed(SYSTEM)

    def halt(self, why, now=False):
        """What has begun ends, and nothing else begins. With `now`, it ends as it is, and it does not count."""
        with self.turn:
            self.stop, self.cut = self.stop or why, self.cut or now
            self.turn.notify_all()
        until = time.monotonic() + TO_LET_GO
        while now and time.monotonic() < until:
            with self.turn:
                busy = list(self.busy)
            if not busy:
                break
            # More than once: the task of one may have been on its way.
            for app in busy:
                with contextlib.suppress(OSError, ValueError):
                    app.call("POST", "/stop", seconds=2)
            time.sleep(0.1)

    def _go_on(self):
        if self.cut:
            raise NotRun(self.stop)

    def _open(self, folder, settings, env):
        # It asks OpenAI for something as it opens, to be quick later.
        self._go_on()
        return App(self.args.app, folder, settings, env, self.key)

    def _ask(self, app, text):
        """The task, and what the app answers when it ends."""
        with self.turn:
            self._go_on()
            self.busy.add(app)
        try:
            answer = app.call("POST", "/task", {"text": text, "wait": True, "max_s": 150}, seconds=170)
            if "result" not in answer:
                # It takes too long and nobody waits for it any more: what it goes on doing would be with the next one.
                with contextlib.suppress(OSError, ValueError):
                    app.call("POST", "/stop", seconds=5)
            return answer
        finally:
            with self.turn:
                self.busy.discard(app)

    def interrupted(self):
        """Ctrl+C. What had begun is already paid for."""
        self.halt("Interrupted: what had begun ended, and nothing else began.")

    def look(self, names):
        """On the screen of somebody, before paying for anything: whether what is on it would spoil every run. The first of these
        whose site lets it in says it."""
        lane = self.lanes.get()
        for name in names:
            self.running = 1
            run = self._run(name, False, 0, *lane, model="simulated")
            if name not in self.shut:
                break
        self.lanes.put(lane)
        if run["end"] == "not run":
            sys.exit(f"nothing was run, because it would not count. {run['note']}")

    def _can_repeat(self):
        """Whether one that was spoiled can be run once more. Here nothing is left of it."""
        return True

    def run(self, name, with_it, turn):
        """One request, from zero, and once more if it was spoiled. None, if nothing else can begin."""
        lane, run = self.lanes.get(), None
        try:
            for _ in range(2):
                if name in self.shut or not self._begins():
                    break
                run = self._run(name, with_it, turn, *lane)
                if run["end"] != "not run" or not self._can_repeat():
                    break
            if run:
                self._keep(run)
            return run
        except BaseException:
            # Here, and not where it is waited for: this lane would begin the next one before that.
            self.halt("This program broke.")
            raise
        finally:
            self.lanes.put(lane)

    def _begins(self):
        """Whether there is money for another run. The ones that are running may still need all of theirs."""
        with self.turn:
            while not self.stop and (short := self.args.budget - self.spent - (self.running + 1) * A_RUN < 0) and self.running:
                self.turn.wait()
            if not self.stop and short:
                self.halt(f"There is not enough left of --budget {self.args.budget}: a run may need {A_RUN} USD.")
            self.running += not self.stop
            return not self.stop

    def _keep(self, run):
        """In the record as soon as it ends: whatever happens after that, it was paid for."""
        with self.turn:
            with self.record.open("a", encoding="utf-8") as f:
                f.write(json.dumps(run) + "\n")
            print(line_of(run), flush=True)
            if run["recipe"] not in self.shut:
                self.spoiled = self.spoiled + 1 if run["end"] == "not run" else 0
            if self.spoiled == 2:
                self.halt(f"Two in a row could not be run. {run['note']}")

    def _run(self, name, with_it, turn, folder, port, debug_port, model=None):
        """One try. What it spends counts, however it ends."""
        recipe, task = next(r for r in self.recipes if r["name"] == name), self.tasks[name]
        say, its = asked(task, turn)
        data, usd, names, settings = None, 0.0, {}, {}
        try:
            emptied(folder)
            data = data_of(folder)
            # The ones that the app gives here and the one that is tested: it may wait, or not be given here any more.
            given = [r for r in self.recipes if r is recipe or ("proof" in r and SYSTEM in r.get("systems", SYSTEMS))]
            save(folder / "recipes.json", {"next": 9999, "recipes": [self._as_given(r) for r in given]})
            settings = self._settings(port, with_it, say, folder / "profile", model)
            done = self._do(task, say, its, given, folder, settings, debug_port, names)
        except Exception as e:
            # The browser, the computer or this program: it says nothing about the recipe.
            done = {"ok": False, "end": "not run", "note": str(e) if isinstance(e, NotRun) else f"{type(e).__name__}: {e}"}
            if isinstance(e, Shut):
                self.shut.add(name)
        finally:
            if data:
                usd = spent(data) * SHARE[self.args.tier]
            with self.turn:
                self.running -= 1
                self.spent += usd
                self.turn.notify_all()
        events = log_of(data) if data else []
        if why := self._no_more(events, settings):
            self.halt(why, now=True)
            done = {**done, "ok": False, "end": "not run", "note": why}
        if data:
            # The look before paying is not one of the runs, and it takes the place of none.
            self._copy(data, f"{name}-look" if model else f"{name}-{'with' if with_it else 'without'}-{turn}")
        return {"recipe": name, "with": with_it, "turn": turn, "mark": mark(recipe if with_it else None, task),
                **self.args.where, "build": self.build, "in": say["in"], "text": say["text"],
                "date": datetime.date.today().isoformat(), "usd": round(usd, 5), **figures(events, names), **done}

    def _as_given(self, recipe):
        """Also one that is not for here any more: it may work now."""
        return {**recipe, "systems": [SYSTEM]}

    def _known(self, app, given):
        """The name of each recipe by its number, which is another every time that the app opens."""
        ours = {r["when"]: r["name"] for r in given}
        return {r["id"]: ours[r["when"]] for r in app.call("GET", "/recipes")["memory"]["recipes"]}

    def _answered(self, app, text, settings):
        """How the task ended and what the app says of it, unless that says nothing about the recipe."""
        answer = self._ask(app, text)
        # To learn from it takes another request, a few seconds later: it would be paid for and not counted.
        app.call("POST", "/memory", {"enabled": False})
        # Before closing all this, which takes a while: meanwhile, the others would go on.
        if why := self._no_more(log_of(app.data), settings):
            self.halt(why, now=True)
        self._go_on()
        if not (result := answer.get("result")):
            # It took too long, or the app did not take it. Its log would tell that it was stopped, which was from here.
            return answer.get("error"), answer.get("message") or ""
        # With a phone, the app tells some of the reasons with words, and they are still in its log.
        ended = [e.get("reason") for e in log_of(app.data) if e.get("event") == "task_ended"]
        end, reason, note = result.get("end"), result.get("reason") or (ended and ended[-1]) or "", result.get("note") or ""
        if reason == "cancelledByUser" or reason.startswith("takeover"):
            self.halt("Somebody stopped it.")
            raise NotRun(f"{reason}: {note}")
        if reason in NOT_ITS_FAULT:
            raise NotRun(f"{reason}: {note}")
        return end, note

    def _do(self, task, say, its, given, folder, settings, debug_port, names):
        """The task, in a folder without anything. What the app answered, and whether it is done."""
        profile = folder / "profile"
        replicas = {site: REPLICAS / file for site, file in task.get("replicas", {}).items()}
        for line in its["before"]:
            command(line, must=True)
        try:
            # The app goes before the browser: with `only_new_windows`, what was open before it is not of the test.
            with (
                contextlib.closing(Desk(folder, self.args.size) if SYSTEM == "linux" else Here()) as desk,
                contextlib.closing(self._open(folder, settings, desk.programs(folder, self.args.browser, profile))) as app,
                contextlib.closing(Browser(self.args.browser, profile, debug_port, task.get("start", ["about:blank"]), replicas,
                                           say["in"], self.args.size, desk.env, desk.flags)) as browser,
            ):
                names.update(self._known(app, given))
                used = {"browser": browser.version, "screen": browser.evaluate(SIZE)}
                time.sleep(task.get("warm", WARM))
                let_in(browser)
                end, note = self._answered(app, say["text"], settings)
                good, trouble = settled(lambda: seen(lambda: all(holds(c, browser, note) for c in its["check"]), False))
                if not good:
                    let_in(browser)
                urls = seen(browser.urls, [])[0]
                # What was left on the screen, to understand the ones that go wrong.
                with contextlib.suppress(OSError):
                    (app.data / "last.jpg").write_bytes(app.ask("GET", "/screen"))
            if good:
                good, trouble = seen(lambda: all(holds_after(c, profile) for c in its["check"]), False)
        finally:
            for line in its["after"]:
                with contextlib.suppress(NotRun):
                    command(line)
        return {"check": good, "ok": good and end in ("finished", "answered"), "end": end, "note": note[:300], "urls": urls,
                **used, **({"looked": trouble} if trouble else {})}

    def _no_more(self, events, settings):
        """Why nothing else can be run after that one, which does not count either."""
        model = settings.get("model", MODEL)
        if no := sorted({e["failure"] for e in events if e.get("event") == "request_failed" and e.get("failure") in NO_MORE}):
            return f"OpenAI answered {' and '.join(no)}."
        used = {e["model"] for e in events if e.get("event") == "session_started" and "model" in e} - {model}
        return f"The app uses {' and '.join(sorted(used))}, and these tests are of {model}." if used else None

    def _copy(self, data, name):
        """What the app wrote, to look at it later. The screen of somebody, only if the model could see it."""
        kept = self.args.work / "runs" / name
        try:
            if kept.exists():
                shutil.rmtree(kept)
            if data.exists():
                shutil.copytree(data, kept, ignore=shutil.ignore_patterns("token"))
        except OSError as e:
            print(f"what the app wrote is not in {kept}: {e}")

    def _settings(self, port, with_it, say, profile, model):
        settings = {
            "port": port,
            "language": "es" if say["in"].startswith("es") else "en",
            "budget_usd": round(A_RUN / SHARE[self.args.tier] - A_REQUEST, 3),
            "max_steps": MOST_REQUESTS,
            "tier": "fast" if self.args.tier == "fast" else "",
            "companion": "no",
            "only_esc_stops": "yes",
            "catalog": "yes" if with_it else "no",
            **({} if SYSTEM == "linux" or self.args.clean else guard(SYSTEM, self.args.browser, profile, self.installed)),
        }
        more = {k: f"{settings[k]}, {v}" if k in OF_THE_PLACE & settings.keys() else v for k, v in self.args.set.items()}
        return {**settings, **more, **({"model": model} if model else {})}


def made(folder):
    """What is kept of the runs has pictures of the screen: git ignores it, wherever that folder is. The whole folder or, if there is
    something of somebody in it, only what is from here."""
    folder.mkdir(parents=True, exist_ok=True)
    kept, ours = folder / ".gitignore", ("runs", "runs.jsonl", "missing.json")
    was = kept.read_text(encoding="utf-8").splitlines() if kept.exists() else []
    if all(file.name in ours or file.name.startswith("lane") for file in folder.iterdir()):
        new = ["*"]
    else:
        new = [line for line in ("/runs/", "/runs.jsonl", "/missing.json", "/lane*/") if not {line, "*"} & set(was)]
    if new:
        kept.write_text("\n".join([*was, *new]) + "\n", encoding="utf-8")


def own_key(file):
    """The OpenAI key, from a file of any editor or from the environment. What is there is never shown, and it does not stay
    there: the browser of the test would have it too."""
    key, where = os.environ.pop("OPENAI_API_KEY", ""), "OPENAI_API_KEY"
    if file:
        where = pathlib.Path(file).expanduser()
        try:
            raw = where.read_bytes()
        except OSError as e:
            sys.exit(f"{where}: {e.strerror}")
        key = raw.decode("utf-16" if raw[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig", errors="replace")
    if not re.fullmatch("[!-~]+", key.strip()):
        sys.exit(f"{where}: it has to have the OpenAI key, in one line and nothing else")
    return key.strip()


def ask_openai(key):
    """The smallest request: whether there is credit."""
    body = {"model": MODEL, "input": "Say ok.", "max_output_tokens": 16, "reasoning": {"effort": "none"}, "store": False}
    request = urllib.request.Request("https://api.openai.com/v1/responses", json.dumps(body).encode(),
                                     {"Authorization": f"Bearer {key}", "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return answer.status == 200
    except (OSError, http.client.HTTPException) as e:
        print(f"OpenAI: {e}", file=sys.stderr)
        return False


def line_of(run):
    arm = "with   " if run["with"] else "without"
    told = f"{'ok ' if run['ok'] else 'BAD'} {run['recipe']:<26} {arm} {run['turn']} {run['in']}"
    told += f"  {run['requests']} req  {run['seconds']} s  {run['usd']:.4f} USD  {run['end']}  {','.join(map(str, run['given']))}"
    more = "  ".join(str(run[k])[:300] for k in ("note", "looked", "urls") if run.get(k))
    return told if run["ok"] else f"{told}\n      {more}"


def asked_for(about):
    """What can be asked for in the tool of a computer and in the one of an iPhone, `phone.py`."""
    def words(text):
        return [word.strip() for word in text.split(",") if word.strip()]

    parser = argparse.ArgumentParser(description=about, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", required=True, type=lambda s: pathlib.Path(s).expanduser().resolve(),
                        help="the executable to test")
    parser.add_argument("--key-file", help="a file with the OpenAI key; without it, OPENAI_API_KEY")
    parser.add_argument("--only", default="", type=words, help="names of recipes, with commas")
    parser.add_argument("--pending", action="store_true", help="the ones of pending.json, not the ones of the catalog")
    parser.add_argument("--arms", type=words, help="with, without, or with,without. If it is not said, without the recipe only "
                                                   "the ones that were never measured like that")
    parser.add_argument("--runs", type=int, help=f"how many of each: if it is not said, {ENOUGH}, or as many as sentences has the "
                                                 "task. With 0, only what came out before")
    parser.add_argument("--first", type=int, default=0, help="the number of the first run, to go on from the ones before it")
    parser.add_argument("--write", action="store_true", help="write what comes out in catalog.json and pending.json")
    parser.add_argument("--tier", choices=tuple(SHARE), default="standard", help="fast costs double")
    parser.add_argument("--port", type=int, default=47830, help="the first of the ports: two for each lane")
    parser.add_argument("--budget", type=float, default=1, help="the most to spend, in USD")
    parser.add_argument("--work", type=lambda s: pathlib.Path(s).expanduser().resolve(), default=pathlib.Path("prove").resolve())
    parser.add_argument("--set", action="append", default=[], help='another setting of the app: --set "effort = none"')
    parser.add_argument("--simulated", action="store_true", help="without a model and for free: only to test this program")
    parser.set_defaults(browser=None, lanes=1, size=SCREEN, clean=True)
    return parser


def answered_to(parser):
    """What was asked for, once it makes sense."""
    args = parser.parse_args()
    if args.arms is not None and not (args.arms and set(args.arms) <= {"with", "without"}):
        parser.error("--arms is with, without, or with,without")
    if "#" in str(args.work):
        parser.error("--work cannot have a #: in the settings of the app, it begins a comment")
    if any("=" not in line for line in args.set):
        parser.error("--set is 'name = value'")
    args.set = {k.strip(): v.strip() for k, v in (line.split("=", 1) for line in args.set)}
    if its_own := sorted(ITS_OWN & set(args.set)):
        parser.error(f"--set cannot change {', '.join(its_own)}: each run has its own")
    if args.write and (args.simulated or args.size != SCREEN or set(args.set) - OF_THE_PLACE):
        parser.error("what goes out is tested with the model and the settings that the app comes with, and on the usual screen")
    if args.simulated:
        args.set["model"] = "simulated"
    others = {k: v for k, v in args.set.items() if k not in OF_THE_PLACE | {"model"}}
    if args.size != SCREEN:
        others["size"] = "x".join(map(str, args.size))
    args.where = {"system": SYSTEM, "model": args.set.get("model", MODEL), "tier": args.tier, **({"set": others} if others else {})}
    return args


def options():
    parser = asked_for(__doc__)
    parser.add_argument("--browser", required=True, type=os.path.expanduser, help="the executable of Chromium, Chrome or Edge")
    parser.add_argument("--lanes", type=int, default=1, help="Linux: how many at the same time, each one on a screen of its own")
    parser.add_argument("--size", default=SCREEN, type=lambda s: tuple(int(n) for n in s.split("x")),
                        help="Linux: the one of the screens, if it is not 1920x1080")
    parser.add_argument("--nobodys-computer", action="store_true", dest="clean", default=False,
                        help="Windows and macOS: this computer, or this account, has nothing of anybody, and the tests may see and "
                             "open everything in it")
    args = answered_to(parser)
    if args.lanes > 1 and SYSTEM != "linux":
        parser.error("here there is only one screen")
    return args


def choose(args, recipes, tasks):
    """The ones to test on this system. Also the ones that failed on it: now they may work."""
    here = [r for r in recipes if SYSTEM in r.get("systems", SYSTEMS) or SYSTEM in r.get("not_on", {})]
    if wrong := sorted(set(args.only) - {r["name"] for r in here}):
        sys.exit(f"not here: {', '.join(wrong)}. There are {', '.join(r['name'] for r in here)}")
    chosen = [r for r in here if not args.only or r["name"] in args.only]
    for recipe in list(chosen):
        others = tasks[recipe["name"]].get("programs")
        if others and SYSTEM != "linux" and not args.clean:
            print(f"left out: {recipe['name']} opens {', '.join(others)}, with what this computer has of somebody (--nobodys-computer)")
            chosen.remove(recipe)
    return chosen


def times(task):
    """How many it takes to ask for it with every sentence, and enough times."""
    return max(ENOUGH, len(task["say"]))


def plan(args, chosen, tasks):
    """What to run, turn by turn, so that a bad moment does not catch all the runs of one. Each time it is another way that goes
    first: an app of a phone remembers what was looked for in it."""
    jobs = []
    for recipe in chosen:
        task = tasks[recipe["name"]]
        last = times(task) if args.runs is None else args.first + args.runs
        arms = args.arms or (["with"] if known(recipe, task, args.where) else ["with", "without"])
        jobs += [(recipe["name"], arm == "with", turn) for turn in range(args.first, last) for arm in arms[::-1 if turn % 2 else 1]]
    return sorted(jobs, key=lambda job: job[2])


def play(args, recipes, tasks, jobs, record, bench=None):
    """Runs them all, while nothing stops it. `bench`: another kind of it, for what is not a computer."""
    if SYSTEM == "mac" and (missing := not_permitted()):
        sys.exit(f"give this terminal {' and '.join(missing)}, in the settings of the system, and open it again")
    if SYSTEM == "mac" and not args.clean and command(["defaults", "read", "com.apple.dock", "autohide"]) != "1":
        sys.exit("hide the Dock, in the settings of the system: it shows the windows that are minimized. README.md says how")
    bench = (bench or Bench)(args, recipes, tasks, record)
    if SYSTEM != "linux":
        bench.look([*dict.fromkeys(name for name, *_ in jobs)])
    if not args.simulated and not ask_openai(bench.key):
        sys.exit("no credit")
    with concurrent.futures.ThreadPoolExecutor(args.lanes) as lanes:
        waiting = {lanes.submit(bench.run, *job) for job in jobs}
        while waiting:
            try:
                # On Windows, Ctrl+C is not heard while it waits.
                done, waiting = concurrent.futures.wait(waiting, timeout=0.5, return_when=concurrent.futures.FIRST_COMPLETED)
                for future in done:
                    future.result()
            except KeyboardInterrupt:
                bench.interrupted()
    print(f"spent {bench.spent:.4f} USD. {bench.stop or ''}")
    # What was run counts all the same: each one knows whether it was refused. After one that was, nobody asks again.
    if not args.simulated and not bench.cut and not ask_openai(bench.key):
        print("there is no credit for anything else")


def main(args=None, chosen=None, bench=None):
    """The last two are for what is not a computer: what is left out of the ones to test, and how they are run."""
    args = args or options()
    catalog, pending, tasks = load(CATALOG)["recipes"], load(PENDING)["recipes"], tasks_of(SYSTEM)
    # One with a number went out and failed: with another version of the app it may work again.
    failed = [r for r in pending if "id" in r]
    # The others have, while they wait, one that no recipe will ever have.
    pending = [{"id": f"f{9000 + i}", **r} for i, r in enumerate(pending)]
    chosen = (chosen or choose)(args, pending if args.pending else catalog + failed, tasks)
    jobs = plan(args, chosen, tasks)
    record = args.work / "runs.jsonl"
    for program in filter(None, (str(args.app), args.browser if jobs else None)):
        if not shutil.which(program):
            sys.exit(f"there is no program {program}")
    if jobs:
        for name in ("SIGINT", "SIGTERM", "SIGHUP"):
            if hasattr(signal, name):
                signal.signal(getattr(signal, name), signal.default_int_handler)
        usually = 0 if args.simulated else len(jobs) * USUALLY * SHARE[args.tier] / SHARE["standard"]
        print(f"{len(jobs)} runs: about {usually:.2f} USD, of --budget {args.budget}", flush=True)
        made(args.work)
        play(args, catalog + [r for r in chosen if r not in catalog], tasks, jobs, record, bench)
    # The ones of the version before are still there, and they say nothing about this one.
    runs, came_out, out = [r for r in lines_of(record) if r.get("build") == build_of(args.app)], [], 0
    for recipe in chosen:
        proof, why, enough = verdict(recipe, tasks[recipe["name"]], runs, args.where)
        out += proof is None and recipe in catalog
        came_out += [(recipe, proof, why)] if enough else []
        print(f"{'proven' if proof else 'OUT   ' if enough else '?     '} {recipe['name']:<26} {why}")
    if args.write and came_out:
        write(came_out, tasks)
    # So that whoever makes a version notices: one of the ones that go out does not work any more, or it is not known.
    sys.exit(1 if out else 0)


if __name__ == "__main__":
    for stream in (sys.stdout, sys.stderr):
        # The console of Windows cannot write every character, and that is no reason to stop.
        stream.reconfigure(errors="replace")
    main()
