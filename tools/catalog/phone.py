"""Tests the recipes that come with the app for an iPhone, on a real one, with the apps and the accounts of whoever has it. As
`prove.py`, which does the counting: the same request with the recipe and without it, and one goes out when it works three
times out of three and is better than having none. See README.md.

    python3 tools/catalog/phone.py --app APP --pending --look                                     which of its apps are there, for free
    python3 tools/catalog/phone.py --app APP --key-file KEY --pending --only shop-search --budget 0.40
    python3 tools/catalog/phone.py --app APP --pending --only shop-search --runs 0 --write        after looking at its pictures
"""

import contextlib
import json
import os
import pathlib
import random
import re
import sys
import time

import prove

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT / "phone"))
import check  # noqa: E402 - the hand of an iPhone is spoken to as there

#: What is not of a computer. A run takes more requests and each one costs more: the prompt is longer.
ITS = {
    "CATALOG": ROOT / "src/phone/catalog.json",
    "PENDING": HERE / "phone/pending.json",
    "TASKS": HERE / "phone/tasks.json",
    "SYSTEM": "iphone",
    "SYSTEMS": ("iphone",),
    "MOST_REQUESTS": 18,
    "USUALLY": 0.03,
    "A_RUN": 0.08,
}
#: Where `iPhone.command` leaves how to speak with the hand.
LINK = "~/.local/share/skydive-for-all/phone/link.json"
OF_A_TASK = {"say", "me", "public", "check"}
OF_A_CHECK = {"app", "shows", "answer"}
#: In seconds: the most that an app takes to come or to go, and what a view needs to stop.
TO_MOVE, A_MOMENT = 10, 0.6


@contextlib.contextmanager
def instead():
    """What `prove.py` has of a computer, as it is for a phone."""
    was = {name: getattr(prove, name) for name in ITS}
    vars(prove).update(ITS)
    try:
        yield
    finally:
        vars(prove).update(was)


class Phone:
    """The iPhone of the tests, by its hand: `phone/PROTOCOL.md`."""

    def __init__(self, link):
        self.hand = check.Hand(prove.load(link))

    def _state(self):
        state = self.hand.state()
        if state["locked"]:
            raise prove.NotRun("the iPhone is locked, or its notices are open")
        return state

    def _until(self, so, trouble):
        until = time.monotonic() + TO_MOVE
        while not so(self._state()):
            if time.monotonic() > until:
                raise prove.NotRun(trouble)
            time.sleep(0.2)

    def begin(self, app):
        """That app closed, and the home screen in front. Where it was left would be the beginning of the next one, with what was
        looked for in it already there."""
        self._state()
        answer = self.hand.ask("POST", "/v1/open", {"id": app})
        if answer.status == 404:
            raise prove.Shut(f"{app} is not on this iPhone")
        if answer.status != 200:
            raise prove.NotRun(f"{app} did not open: {check.told(answer)}")
        self._until(lambda state: state["app"]["id"] == app, f"{app} did not come to the front")
        time.sleep(A_MOMENT)
        width, height = self._state()["size"]
        middle = width / 2
        # From the edge to the middle, and there for a while: the switcher, with that app in front of the others.
        self._touch([middle, height - 2, 0], [middle, height * 0.6, 400], [middle, height * 0.6, 1300])
        self._until(lambda state: (state["under"] or {}).get("id") == "*", "the apps switcher did not open")
        time.sleep(A_MOMENT)
        cards = self._names()
        self._touch([middle, height / 2, 0], [middle, height * 0.05, 250])
        time.sleep(A_MOMENT)
        left = self._names()
        self.hand.order("/v1/button", button="home")
        self._until(lambda state: state["app"]["id"] == check.HOME and not state["under"], "the home screen did not come")
        if len(left) >= len(cards):
            raise prove.NotRun(f"{app} did not close in the apps switcher")

    def _touch(self, *points):
        self.hand.order("/v1/touch", fingers=[list(points)])

    def _names(self):
        return [e["label"] for e in self.hand.controls()]

    def holds(self, asked, note):
        """Whether what a check asks for is so. All of its parts have to be."""
        state = self._state()
        if "app" in asked and state["app"]["id"] != asked["app"]:
            return False
        if "answer" in asked and not re.search(asked["answer"], note, re.I):
            return False
        return "shows" not in asked or any(re.search(asked["shows"], label, re.I) for label in self._labels(*state["size"]))

    def _labels(self, width, height):
        """What can be read: first what can be touched, which comes all at once, and then the rest, here and there. Not what is
        written in a field, which the hand never gives: something that was not sent is not there."""
        yield from self._names()
        for y in range(70, int(height), 36):
            for x in (0.2, 0.5, 0.8):
                yield from (e["label"] for e in self.hand.at(width * x, y))


class Bench(prove.Bench):
    """The same runs, with an iPhone in the place of a screen and a browser."""

    def __init__(self, args, *more):
        super().__init__(args, *more)
        self.phone = Phone(args.link)

    def _as_given(self, recipe):
        # The app takes a phone for none of the systems of a computer.
        return {k: v for k, v in recipe.items() if k != "systems"}

    def _open(self, folder, settings, env):
        self._go_on()
        return prove.App(self.args.app, folder, settings, env, self.key, ("phone", "serve", "--link", str(self.args.link)))

    def _do(self, task, say, its, given, folder, settings, debug_port, names):
        # Another number each time, so that the message of before is not taken for this one. The name of whoever has the phone is
        # only in what is asked for: what is written down may go to the repository.
        words = {"code": random.randrange(1000, 10000), "me": self.args.me.get(task.get("me"), "")}
        self.phone.begin(say["app"])
        # On Linux, its lock would be the one of the app that is installed.
        (folder / "run").mkdir(mode=0o700)
        env = dict(os.environ, XDG_DATA_HOME=str(folder / "data"), XDG_RUNTIME_DIR=str(folder / "run"))
        with contextlib.closing(self._open(folder, settings, env)) as app:
            names.update(self._known(app, given))
            end, note = self._answered(app, prove.fill(say["text"], words), settings)
            looked = prove.fill(its["check"], words)
            good, _ = prove.settled(lambda: (all(self.phone.holds(c, note) for c in looked), None))
            with contextlib.suppress(OSError):
                (app.data / "last.jpg").write_bytes(app.ask("GET", "/screen"))
        return {"check": good, "ok": good and end in ("finished", "answered"), "end": end, "note": note[:300]}


def options():
    parser = prove.asked_for(__doc__)
    parser.add_argument("--link", type=lambda s: pathlib.Path(s).expanduser().resolve(), default=pathlib.Path(LINK).expanduser(),
                        help="the file that says how to speak with the hand of the iPhone")
    parser.add_argument("--me", action="append", default=[], metavar="APP=NAME",
                        help='who to write to in that app: you, as you are called in it, or somebody who knows. --me "WhatsApp=Ana"')
    parser.add_argument("--bad", action="append", default=[], metavar="RUN",
                        help="one that was not done, as you have seen in its picture: --bad shop-search-with-1")
    parser.add_argument("--look", action="store_true",
                        help="only open and close the apps of those recipes, without a model and without writing anything in them")
    args = prove.answered_to(parser)
    if any("=" not in line for line in args.me):
        parser.error("--me is 'app = name'")
    args.me = {k.strip(): v.strip() for k, v in (line.split("=", 1) for line in args.me)}
    if wrong := [name for name in args.bad if not re.fullmatch(r".+-(with|without)-\d+", name)]:
        parser.error(f"--bad {wrong[0]}: it is the name of a folder of {args.work / 'runs'}")
    if (args.write or args.bad) and args.runs != 0:
        parser.error("look first at the last picture of each run, last.jpg, in the folders of runs/. Then, --runs 0 --write")
    return args


def choose(args, recipes, tasks):
    """The ones that can be tested without surprises for whoever has the phone."""
    chosen = []
    for recipe in prove.choose(args, recipes, tasks):
        name, task = recipe["name"], tasks[recipe["name"]]
        if args.runs == 0:
            chosen.append(recipe)
        elif "public" in task and name not in args.only:
            print(f"left out: {name} is only run with its name in --only: {task['public']}")
        elif "me" in task and not args.me.get(task["me"]):
            print(f'left out: {name} writes to somebody: --me "{task["me"]}=NAME"')
        else:
            chosen.append(recipe)
    return chosen


def look(args):
    """Every app of those recipes, opened and closed as before a run. Whether it went well: one that is not there is only told."""
    recipes, tasks = prove.load(prove.PENDING if args.pending else prove.CATALOG)["recipes"], prove.tasks_of(prove.SYSTEM)
    its, well = Phone(args.link), True
    for app in dict.fromkeys(say["app"] for recipe in prove.choose(args, recipes, tasks) for say in tasks[recipe["name"]]["say"]):
        try:
            its.begin(app)
            print(f"{app}: it opens and closes", flush=True)
        except prove.NotRun as e:
            print(e, flush=True)
            well = well and isinstance(e, prove.Shut)
    return well


def corrected(record, bad):
    """What somebody saw in the picture of a run counts more than what was read in it."""
    runs = prove.lines_of(record)
    for name in bad:
        its = [r for r in runs if name == f"{r['recipe']}-{'with' if r['with'] else 'without'}-{r['turn']}"]
        if not its:
            sys.exit(f"there is no run {name} in {record}")
        its[-1].update(ok=False, check=False, looked="somebody saw that it was not done")
    record.write_text("".join(json.dumps(run) + "\n" for run in runs), encoding="utf-8")


def main():
    with instead():
        args = options()
        if args.look:
            sys.exit(0 if look(args) else 1)
        if args.bad:
            corrected(args.work / "runs.jsonl", args.bad)
        prove.main(args, choose, Bench)


if __name__ == "__main__":
    main()
