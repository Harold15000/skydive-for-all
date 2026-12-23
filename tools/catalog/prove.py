"""Tests the recipes that come with the app, with the real model: the same request with the recipe and without it, each time
from zero. One goes out when it works three times out of three and is better than having none. See README.md.

    python3 tools/catalog/prove.py --app APP --browser CHROME --key-file KEY                        the ones that go out
    python3 tools/catalog/prove.py … --pending --only slack-message --write                         one that waits
"""

import argparse
import concurrent.futures
import contextlib
import datetime
import hashlib
import json
import os
import pathlib
import plistlib
import queue
import re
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

from browser import Browser, preference, visited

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
#: More requests than any of these tasks needs: a run that gets lost does not go on forever.
MOST_REQUESTS = 14
#: The seconds between opening the pages and asking, if the task does not say others.
WARM = 2
#: How long what the app did may take to be seen in the page.
TO_SETTLE = 5
#: What a task can have, and each of its checks: README.md says what they are.
OF_A_TASK = {"say", "start", "warm", "replicas", "check", "programs", "before", "after"}
OF_A_CHECK = {"url", "js", "site", "file", "answer", "preference", "is", "not_visited", "run", "gives"}
#: The shortcuts that would bring something of whoever has the computer to the front.
OTHER_WINDOWS = {
    "windows": "win, alt+tab, alt+shift+tab, ctrl+alt+tab, alt+esc, ctrl+esc, ctrl+shift+esc",
    "mac": "cmd+tab, cmd+shift+tab, cmd+space, cmd+h, ctrl+up, ctrl+down",
}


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
    path.write_text(written(value), encoding="utf-8")


# Whether a recipe goes out.


def mark(recipe, task):
    """What was tested: with other steps, another task or another replica, the runs of before say nothing. Without a recipe,
    only the task."""
    tested = [(recipe or {}).get(k) for k in ("when", "app", "steps", "avoid", "said")] + [task]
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


def verdict(recipe, task, runs, where):
    """The proof of a recipe and its figures, or None and why there is none; and whether there are enough runs to say so. Every
    run of these steps counts, also the ones that failed: `where` is the system, the model and the tier."""

    def here(record):
        return all(record.get(k) == v for k, v in where.items())

    def alike(record):
        return all(record.get(k) == v for k, v in where.items() if k != "system")

    runs = [r for r in runs if r["mark"] == mark(recipe if r["with"] else None, task) and r["end"] != "not run" and here(r)]
    with_it = [r for r in runs if r["with"]]
    without = summary([r for r in runs if not r["with"]])
    if not without["runs"]:
        # The ones of another system, if it was not measured in this one: the pages and the model are the same.
        known = sorted(filter(alike, recipe.get("proof", [])), key=here, reverse=True)
        if known:
            without = known[0]["without"] if here(known[0]) else {"system": known[0]["system"], **known[0]["without"]}
    ours = summary(with_it)
    missed = [r["text"] for r in with_it if recipe["name"] not in r["given"]]
    figures = (f"{ours['requests']} requests and {ours['seconds']} s with it, "
               f"{without['requests']} and {without['seconds']} without ({without['wins']} of {without['runs']})")
    if missed:
        return None, f"it is not found by «{missed[0]}»", True
    if ours["wins"] < ours["runs"]:
        return None, f"it works {ours['wins']} of {ours['runs']} times: {figures}", True
    if ours["runs"] < ENOUGH:
        return None, f"tested {ours['runs']} times with it, and it takes {ENOUGH}", False
    if without["runs"] < ENOUGH:
        return None, f"tested {without['runs']} times without it, and it takes {ENOUGH}", False
    # The seconds of another computer cannot be compared.
    if not better(ours, {**without, "seconds": 0} if "system" in without else without):
        return None, f"no better than having none: {figures}", True
    last = max(with_it, key=lambda r: r["date"])
    return {**where, "app": last["app"], "date": last["date"], "with": ours, "without": without}, figures, True


def settle(catalog, pending, name, system, proof, why):
    """Writes down what came out. A recipe that is proven goes into the catalog, with a number that nobody had. One that is
    not, waits with the reason; and one that went out and fails now is not given on that system any more."""
    shipped = next((r for r in catalog["recipes"] if r["name"] == name), None)
    if shipped is None:
        waiting = next(r for r in pending["recipes"] if r["name"] == name)
        if proof is None:
            waiting["why"] = why
            return
        pending["recipes"].remove(waiting)
        number = waiting.pop("id", None)
        if number is None:
            number = f"f{catalog['next']}"
            catalog["next"] += 1
        waiting.pop("why", None)
        catalog["recipes"].append({"id": number, **waiting, "proof": [proof]})
        return
    others = [p for p in shipped["proof"] if p["system"] != system]
    if not others and not proof:
        catalog["recipes"].remove(shipped)
        del shipped["proof"]
        pending["recipes"].append({**shipped, "why": why})
        return
    not_on = shipped.pop("not_on", {})
    not_on.pop(system, None)
    if proof:
        others.append(proof)
    else:
        not_on[system] = why
    shipped["proof"] = others
    if not_on:
        shipped["not_on"] = not_on
    if not_on or shipped.get("systems"):
        given = {s for s in shipped.get("systems") or SYSTEMS} | {system}
        shipped["systems"] = [s for s in SYSTEMS if s in given and s not in not_on]


# What it takes to run one.


class Desk:
    """A screen of its own, on Linux: a sway without a monitor. Nobody sees it, and it does not see anybody."""

    def __init__(self, folder, size):
        folder.mkdir(parents=True, exist_ok=True)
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
            self.process = subprocess.Popen(["sway", "-c", str(config)], env=alone, stdout=log, stderr=log,
                                            start_new_session=True)
        for _ in range(100):
            screens = [p for p in run.glob("wayland-*") if p.is_socket()]
            doors = list(run.glob("sway-ipc.*.sock"))
            if screens and doors:
                break
            time.sleep(0.1)
        else:
            raise RuntimeError(f"sway did not start: see {folder / 'sway.log'}")
        self.env = dict(env, WAYLAND_DISPLAY=str(screens[0]), SWAYSOCK=str(doors[0]))
        self.flags = ["--ozone-platform=wayland"]

    def programs(self, folder, browser, profile):
        """The only program that is installed in this desk is the browser of the test."""
        entry = folder / "data" / "applications" / "google-chrome.desktop"
        entry.parent.mkdir(parents=True)
        started = " ".join([browser, f"--user-data-dir={profile}", *self.flags])
        entry.write_text(f"[Desktop Entry]\nType=Application\nName=Google Chrome\nExec={started} %U\n"
                         "Categories=Network;WebBrowser;\n")
        return dict(self.env, XDG_DATA_HOME=str(folder / "data"), XDG_DATA_DIRS=str(folder / "none"))

    def close(self):
        self.process.terminate()
        self.process.wait(10)
        self.sockets.cleanup()


class Here:
    """Windows and macOS: the screen of whoever runs the tests, with the programs that are installed."""

    env = None
    flags = ()

    def programs(self, folder, browser, profile):
        return dict(os.environ, XDG_DATA_HOME=str(folder / "data"))

    def close(self):
        pass


def guard(system, browser, profile, recipes, allowed):
    """The settings for the computer of somebody: the screen goes to the model only while all that is on it was opened by
    the test, and no other program is opened or brought to the front."""
    program = pathlib.PureWindowsPath(browser).stem if system == "windows" else bundle(browser)
    # With an account in them: the apps that the local copies stand in for, and the browsers as the menu opens them.
    theirs = {r["app"].lower() for r in recipes if r.get("app")} | {"microsoft edge", "google chrome", "chromium"}
    return {
        "only_new_windows": "yes",
        "allowed_apps": ", ".join([program, *allowed]),
        "browser_profile": str(profile),
        "blocked_apps": ", ".join(sorted(theirs)),
        "blocked_keys": OTHER_WINDOWS[system],
        **({"ignored_overlays": "Window Server, Dock"} if system == "mac" else {}),
    }


def bundle(program):
    """How macOS calls the app that this executable is in."""
    with open(pathlib.Path(program).parent.parent / "Info.plist", "rb") as file:
        return plistlib.load(file)["CFBundleIdentifier"]


def not_allowed(task, allowed):
    """The programs that a task opens, besides the browser, and that nobody said it could."""
    known = {a.lower() for a in allowed}
    return [p for p in task.get("programs", []) if p.lower() not in known]


class App:
    """The app, with a data folder of its own, for one task."""

    def __init__(self, program, folder, settings, env, key):
        if SYSTEM == "windows":
            # There, the data are next to the program.
            home = folder / "app"
            home.mkdir(parents=True)
            program = shutil.copy2(program, home)
            self.data = home / "data"
        else:
            self.data = folder / "data" / NAME
        self.data.mkdir(parents=True, mode=0o700)
        (self.data / f"{NAME}.conf").write_text("".join(f"{k} = {v}\n" for k, v in settings.items()), encoding="utf-8")
        self.url = f"http://127.0.0.1:{settings['port']}"
        env = dict(env, SKYDIVE_CATALOG=str(folder / "recipes.json"))
        if key:
            env["OPENAI_API_KEY"] = key
        with open(folder / "app.log", "w") as log:
            self.process = subprocess.Popen([str(program)], env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        for _ in range(100):
            with contextlib.suppress(OSError, ValueError):
                self.call("GET", "/status")
                return
            if self.process.poll() is not None:
                break
            time.sleep(0.1)
        said = (folder / "app.log").read_text(errors="replace").strip()
        self.close()
        raise RuntimeError(f"the app did not start: {said or 'is it already open?'}")

    def ask(self, method, path, body=None, seconds=10):
        token = (self.data / "token").read_text(encoding="utf-8").strip()
        request = urllib.request.Request(
            self.url + path, None if body is None else json.dumps(body).encode(),
            {"Authorization": f"Bearer {token}", "Content-Type": "application/json"}, method=method)
        try:
            with urllib.request.urlopen(request, timeout=seconds) as answer:
                return answer.read()
        except urllib.error.HTTPError as e:
            return e.read()

    def call(self, *request, **more):
        return json.loads(self.ask(*request, **more) or b"{}")

    def log(self):
        lines = []
        for file in sorted((self.data / "logs").glob("*.jsonl")):
            for line in file.read_text(encoding="utf-8", errors="replace").splitlines():
                with contextlib.suppress(ValueError):
                    lines.append(json.loads(line))
        return lines

    def spent(self):
        """In USD, at the prices of the fast tier: the app does not count with others."""
        file = self.data / "spend.jsonl"
        if not file.exists():
            return 0.0
        return sum(json.loads(line).get("usd") or 0 for line in file.read_text(encoding="utf-8").splitlines() if line.strip())

    def close(self):
        with contextlib.suppress(OSError, ValueError):
            self.call("POST", "/quit")
        try:
            self.process.wait(8)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(8)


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


def asked(task, turn):
    """How a task is asked for that time, and what has to be done and looked at with that sentence."""
    say = task["say"][turn % len(task["say"])]
    return say, {part: fill(task.get(part, []), {"system": SYSTEM, **say}) for part in ("before", "check", "after")}


def holds(check, browser, note):
    """Whether what a check asks for is so, with everything still open. All of its parts have to be."""
    if "url" in check and not any(re.search(check["url"], url) for url in browser.urls()):
        return False
    if "js" in check and browser.evaluate(check["js"], check.get("site")) is not True:
        return False
    if "answer" in check and not re.search(check["answer"], note or ""):
        return False
    if "file" in check and not list(browser.downloads.glob(check["file"])):
        return False
    return "run" not in check or re.search(check["gives"], command(check["run"])) is not None


def holds_after(check, profile):
    """The parts that a browser only writes down when it closes."""
    if "preference" in check and preference(profile, check["preference"]) != check["is"]:
        return False
    return "not_visited" not in check or not any(check["not_visited"] in url for url in visited(profile))


def command(line):
    """What a program of the system says."""
    done = subprocess.run(line, capture_output=True, text=True, timeout=20, check=False)
    return (done.stdout + done.stderr).strip()


class Bench:
    def __init__(self, args, recipes, tasks):
        self.args = args
        self.recipes = recipes
        self.tasks = tasks
        self.key = os.environ.get("OPENAI_API_KEY")
        if args.key_file:
            self.key = pathlib.Path(args.key_file).expanduser().read_text(encoding="utf-8").strip()
        self.spent = 0.0
        self.stop = None
        self.lock = threading.Lock()
        self.lanes = queue.Queue()
        self.desks = []
        for n in range(args.lanes):
            # By its port: two of these programs with other ports can share the work folder.
            folder = args.work / f"lane{args.port + n}"
            desk = Desk(folder, args.size) if SYSTEM == "linux" else Here()
            self.desks.append(desk)
            self.lanes.put((folder, args.port + n, args.port + args.lanes + n, desk))

    def close(self):
        for desk in self.desks:
            desk.close()

    def run(self, name, with_it, turn):
        """One request, from zero. None, if there was no money left for it."""
        lane = self.lanes.get()
        try:
            trouble = ""
            for _ in range(2):
                if self.stop or self.spent >= self.args.budget:
                    return None
                try:
                    return self._run(name, with_it, turn, *lane)
                except (OSError, RuntimeError, TimeoutError) as e:
                    # The browser or the desk: it says nothing about the recipe.
                    trouble = f"{type(e).__name__}: {e}"
            return {**self._about(name, with_it, turn), "ok": False, "end": "not run", "note": trouble, "requests": 0,
                    "seconds": None, "usd": 0.0, "given": []}
        finally:
            self.lanes.put(lane)

    def _about(self, name, with_it, turn):
        task = self.tasks[name]
        say, _ = asked(task, turn)
        recipe = next(r for r in self.recipes if r["name"] == name)
        return {"recipe": name, "with": with_it, "turn": turn, "mark": mark(recipe if with_it else None, task),
                **self.args.where, "in": say["in"], "text": say["text"], "date": datetime.date.today().isoformat()}

    def _run(self, name, with_it, turn, lane, port, debug_port, desk):
        task = self.tasks[name]
        say, its = asked(task, turn)
        folder = lane / "now"
        if folder.exists():
            shutil.rmtree(folder)
        folder.mkdir(parents=True)
        save(folder / "recipes.json", {"next": 9999, "recipes": self.recipes})
        profile = folder / "profile"
        replicas = {site: REPLICAS / file for site, file in task.get("replicas", {}).items()}
        for line in its["before"]:
            command(line)
        try:
            env = desk.programs(folder, self.args.browser, profile)
            # The app goes first: with `only_new_windows`, what was open before it is not of the test.
            with (
                contextlib.closing(App(self.args.app, folder, self._settings(port, with_it, say, profile), env, self.key)) as app,
                contextlib.closing(Browser(self.args.browser, profile, debug_port, task.get("start", ["about:blank"]), replicas,
                                           say["in"], self.args.size, desk.env, desk.flags)) as browser,
            ):
                time.sleep(task.get("warm", WARM))
                answer = app.call("POST", "/task", {"text": say["text"], "wait": True, "max_s": 150}, seconds=170)
                result = answer.get("result") or {"end": answer.get("error", "?"), "note": answer.get("message", "")}
                until = time.monotonic() + TO_SETTLE
                while not (good := all(holds(c, browser, result.get("note")) for c in its["check"])) and time.monotonic() < until:
                    time.sleep(0.25)
                urls = browser.urls()
                # What was left on the screen, to understand the ones that go wrong.
                (app.data / "last.jpg").write_bytes(app.ask("GET", "/screen"))
            good = good and all(holds_after(c, profile) for c in its["check"])
        finally:
            for line in its["after"]:
                command(line)
        kept = self.args.work / "runs" / f"{name}-{'with' if with_it else 'without'}-{turn}"
        if kept.exists():
            shutil.rmtree(kept)
        shutil.copytree(app.data, kept, ignore=shutil.ignore_patterns("token"))
        return {**self._about(name, with_it, turn), **self._figures(app.log(), app.spent()), "check": good,
                "ok": good and result.get("end") in ("finished", "answered"), "end": result.get("end"),
                "note": (result.get("note") or "")[:300], "urls": urls}

    def _figures(self, events, usd):
        """What the log of the app tells about a run."""
        usd *= 1 if self.args.tier == "fast" else 0.5
        with self.lock:
            self.spent += usd
        failed = [json.dumps(e) for e in events if e.get("event") == "request_failed"]
        if any(word in e for e in failed for word in ("429", "quota", "credit")):
            self.stop = "OpenAI answered 429: there is no credit left, or too many requests."
        first = {e.get("event"): e for e in reversed(events)}
        started, ended = first.get("task_started"), first.get("task_ended")
        names = {r["id"]: r["name"] for r in self.recipes}
        given = [i for e in events if e.get("event") == "recipes_searched" for i in e.get("found", [])]
        return {
            "app": first.get("session_started", {}).get("version", "?"),
            "requests": sum(1 for e in events if e.get("event") == "request_sent"),
            "seconds": round((ended["t_ms"] - started["t_ms"]) / 1000, 2) if started and ended else None,
            "usd": round(usd, 5),
            "given": [names.get(i, i) for i in given],
        }

    def _settings(self, port, with_it, say, profile):
        return {
            "port": port,
            "language": "es" if say["in"].startswith("es") else "en",
            "budget_usd": round(max(self.args.budget - self.spent, 0.01), 3),
            "max_steps": MOST_REQUESTS,
            "tier": "fast" if self.args.tier == "fast" else "",
            "companion": "no",
            "only_esc_stops": "yes",
            "catalog": "yes" if with_it else "no",
            **({} if SYSTEM == "linux" else guard(SYSTEM, self.args.browser, profile, self.recipes, self.args.allow)),
            **self.args.set,
        }


def ask_openai(key):
    """The smallest request: whether there is credit."""
    body = {"model": MODEL, "input": "Say ok.", "max_output_tokens": 16, "reasoning": {"effort": "none"}, "store": False}
    request = urllib.request.Request("https://api.openai.com/v1/responses", json.dumps(body).encode(),
                                     {"Authorization": f"Bearer {key}", "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return answer.status == 200
    except urllib.error.HTTPError as e:
        print(f"OpenAI answered {e.code}", file=sys.stderr)
        return False


def line_of(run):
    arm = "with   " if run["with"] else "without"
    told = f"{'ok ' if run['ok'] else 'BAD'} {run['recipe']:<26} {arm} {run['turn']} {run['in']}"
    told += f"  {run['requests']} req  {run['seconds']} s  {run['usd']:.4f} USD  {run['end']}  {','.join(run['given'])}"
    return told if run["ok"] else f"{told}\n      {run['note'][:200]}  {str(run.get('urls'))[:300]}"


def options():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", required=True, type=lambda s: pathlib.Path(s).expanduser().resolve(),
                        help="the executable to test")
    parser.add_argument("--browser", required=True, type=os.path.expanduser, help="the executable of Chromium, Chrome or Edge")
    parser.add_argument("--key-file", help="a file with the OpenAI key; without it, OPENAI_API_KEY")
    parser.add_argument("--only", default="", help="names of recipes, with commas")
    parser.add_argument("--pending", action="store_true", help="the ones of pending.json, not the ones of the catalog")
    parser.add_argument("--arms", default="with,without", help="with, without, or both")
    parser.add_argument("--runs", type=int, default=ENOUGH, help="how many of each; with 0, only what came out before")
    parser.add_argument("--first", type=int, default=0, help="the number of the first run, to go on from others")
    parser.add_argument("--write", action="store_true", help="write what comes out in catalog.json and pending.json")
    parser.add_argument("--tier", choices=("standard", "fast"), default="standard", help="fast costs double")
    parser.add_argument("--lanes", type=int, default=1, help="Linux: how many at the same time, each one on a screen of its own")
    parser.add_argument("--size", default="1920x1080", type=lambda s: tuple(int(n) for n in s.split("x")))
    parser.add_argument("--port", type=int, default=47830, help="the first of the ports: two for each lane")
    parser.add_argument("--budget", type=float, default=0.5, help="the most to spend, in USD")
    parser.add_argument("--work", type=lambda s: pathlib.Path(s).expanduser().resolve(), default=pathlib.Path("prove").resolve())
    parser.add_argument("--set", action="append", default=[], help="another setting of the app: --set 'effort = none'")
    parser.add_argument("--allow", default="", help="Windows and macOS: programs that the tests may open and show, with commas")
    parser.add_argument("--simulated", action="store_true", help="without a model and for free: only to test this program")
    args = parser.parse_args()
    if args.lanes > 1 and SYSTEM != "linux":
        parser.error("here there is only one screen")
    if args.simulated and args.write:
        parser.error("without a model there is nothing to write")
    args.set = {k.strip(): v.strip() for k, v in (line.split("=", 1) for line in args.set)}
    args.allow = [name.strip() for name in args.allow.split(",") if name.strip()]
    if args.simulated:
        args.set["model"] = "simulated"
    args.where = {"system": SYSTEM, "model": args.set.get("model", MODEL), "tier": args.tier}
    return args


def play(args, recipes, tasks, jobs, record):
    """Runs them all, and leaves each one in the record as soon as it ends."""
    bench = Bench(args, recipes, tasks)
    try:
        if not args.simulated and not ask_openai(bench.key):
            sys.exit("no credit")
        with concurrent.futures.ThreadPoolExecutor(args.lanes) as lanes:
            waiting = {lanes.submit(bench.run, *job) for job in jobs}
            while waiting:
                try:
                    done, waiting = concurrent.futures.wait(waiting, return_when=concurrent.futures.FIRST_COMPLETED)
                except KeyboardInterrupt:
                    bench.stop = "Interrupted: what had begun ended, and nothing else began."
                    continue
                for run in filter(None, (future.result() for future in done)):
                    with record.open("a", encoding="utf-8") as f:
                        f.write(json.dumps(run, ensure_ascii=False) + "\n")
                    print(line_of(run), flush=True)
    finally:
        bench.close()
    print(f"spent {bench.spent:.4f} USD. {bench.stop or ''}")
    if not args.simulated and not ask_openai(bench.key):
        sys.exit("the last runs may not count: there is no credit")


def main():
    args = options()
    catalog, pending, tasks = load(CATALOG), load(PENDING), load(TASKS)
    # While they wait, a number that no recipe will ever have.
    waiting = [{**r, "id": f"f{9000 + i}"} for i, r in enumerate(pending["recipes"])]
    recipes = catalog["recipes"] + (waiting if args.pending else [])
    asked = args.only.split(",") if args.only else [r["name"] for r in (waiting if args.pending else recipes)]
    chosen = [r for r in recipes if r["name"] in asked and r["name"] in tasks and SYSTEM in (r.get("systems") or SYSTEMS)]
    for recipe in list(chosen):
        if others := not_allowed(tasks[recipe["name"]], args.allow):
            print(f"left out: {recipe['name']} opens {', '.join(others)}, and --allow does not say so")
            chosen.remove(recipe)
    args.work.mkdir(parents=True, exist_ok=True)
    record = args.work / "runs.jsonl"
    jobs = [(r["name"], arm == "with", turn) for turn in range(args.first, args.first + args.runs) for r in chosen
            for arm in args.arms.split(",")]
    if jobs:
        for name in (signal.SIGINT, signal.SIGTERM):
            signal.signal(name, signal.default_int_handler)
        play(args, recipes, tasks, jobs, record)
    runs = [json.loads(line) for line in record.read_text(encoding="utf-8").splitlines()] if record.exists() else []
    out = 0
    for recipe in chosen:
        proof, why, enough = verdict(recipe, tasks[recipe["name"]], runs, args.where)
        out += proof is None
        print(f"{'proven' if proof else 'OUT   ' if enough else '?     '} {recipe['name']:<26} {why}")
        if args.write and enough:
            settle(catalog, pending, recipe["name"], SYSTEM, proof, why)
    if args.write:
        save(CATALOG, catalog)
        save(PENDING, pending)
    # So that whoever makes a version notices: one of the ones that go out does not work any more, or it is not known.
    sys.exit(1 if out and not args.pending else 0)


if __name__ == "__main__":
    main()
