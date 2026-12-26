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
    "TO_SETTLE": 12,
    "USUALLY": 0.03,
    "A_RUN": 0.08,
    # Without its picture, or with its lock, what the app says is of the phone.
    "NOT_ITS_FAULT": prove.NOT_ITS_FAULT | {"streamStalled"},
}
#: Where `phone/ios/start` leaves how to speak with the hand.
LINK = "~/.local/share/skydive-for-all/phone/link.json"
OF_A_TASK = {"say", "me", "mine", "careful", "check"}
OF_A_CHECK = {"app", "shows", "top", "answer"}
#: In seconds: the most that an app takes to come or to go, what a view needs to stop, and what the first page of an app takes.
TO_MOVE, A_MOMENT, A_PAGE = 10, 0.6, 2.5
#: How much of the screen is its top, where a chat says who it is with. The rows of the other ones begin under it.
TOP = 0.2
#: In the work folder, the apps of each recipe that the iPhone did not have.
MISSING = "missing.json"
#: What is told of a run that ended as it began, in an app that opens where it was left: it was done, or it was not.
SAME = "what it looks for was there before it began, and nothing else says that it was done: if its picture does, --good RUN"


@contextlib.contextmanager
def instead():
    """What `prove.py` has of a computer, as it is for a phone."""
    was = {name: getattr(prove, name) for name in ITS}
    vars(prove).update(ITS)
    try:
        yield
    finally:
        vars(prove).update(was)


class Odd(prove.NotRun):
    """An app that does not do as the others: it is left out, and they go on."""


class Phone:
    """The iPhone of the tests, by its hand: `phone/PROTOCOL.md`. `go_on` does not let it, if whoever has it wants it back."""

    def __init__(self, link, go_on=lambda: None):
        self.hand, self.go_on = check.Hand(prove.load(link)), go_on

    def _asked(self, question):
        """What the hand answers, which may be late while an app opens."""
        until = time.monotonic() + TO_MOVE
        while True:
            self.go_on()
            try:
                return question()
            except check.Late:
                if time.monotonic() > until:
                    raise
                time.sleep(0.2)

    def _state(self):
        state = self._asked(self.hand.state)
        if state["locked"]:
            raise prove.NotRun("the iPhone is locked, or its notices are open")
        return state

    def _until(self, so, trouble):
        until = time.monotonic() + TO_MOVE
        while not so(self._state()):
            if time.monotonic() > until:
                raise trouble
            time.sleep(0.2)

    def begin(self, app, looked=()):
        """That app closed, and the home screen in front: where it was left would be the beginning of the next one. `looked`: the checks
        of the run. If they are so before it begins, as in a shop that shows what was looked for the last time, what its first page has
        is given, and seeing it in the end says nothing."""
        name = self._open(app)["app"]["name"]
        if not name:
            raise Odd(f"the iPhone does not say what {app} is called, and it could not be closed")
        # Opened from an app, the switcher has the one before it in the middle, and the home button goes back to that app.
        self._go_home()
        width, height = self._state()["size"]
        middle = width / 2
        # From the edge to the middle, and there for a while: the switcher, with the last app that was open in the middle.
        self._touch([middle, height - 2, 0], [middle, height * 0.6, 400], [middle, height * 0.6, 1300])
        self._until(lambda state: (state["under"] or {}).get("id") == "*", prove.NotRun("the apps switcher did not open"))
        time.sleep(A_MOMENT)
        was_there = is_there = self._is_the_card(name, middle, height / 2)
        if was_there:
            self._touch([middle, height / 2, 0], [middle, height * 0.05, 250])
            time.sleep(A_MOMENT)
            # That one: another one takes its place.
            is_there = self._is_the_card(name, middle, height / 2)
        self._go_home()
        if not was_there:
            raise Odd(f"{app} was not in the middle of the apps switcher, and nothing was closed")
        if is_there:
            raise Odd(f"{app} did not close in the apps switcher")
        there = frozenset()
        if looked:
            self._open(app)
            time.sleep(A_PAGE)
            if all(self.holds(asked, "") for asked in looked):
                there = frozenset(label for label, _ in self._labels())
            self._go_home()
        return there

    def _open(self, app):
        """In front, and what the phone says then."""
        self._state()
        answer = self.hand.ask("POST", "/v1/open", {"id": app})
        if answer.status == 404:
            raise prove.Shut(f"{app} is not on this iPhone")
        # One that is late may be opening it.
        if answer.status not in (200, 504):
            raise Odd(f"{app} did not open: {check.told(answer)}")
        self._until(lambda state: state["app"]["id"] == app, Odd(f"{app} did not come to the front"))
        time.sleep(A_MOMENT)
        return self._state()

    def _go_home(self):
        self.go_on()
        self.hand.order("/v1/button", button="home")
        self._until(lambda state: state["app"]["id"] == check.HOME and not state["under"], prove.NotRun("the home screen did not come"))

    def _is_the_card(self, name, x, y):
        # By what is there: iOS does not say that the cards can be touched. And Google is not Google Maps.
        return any(e["label"] == name or e["label"].startswith(f"{name},") for e in self._asked(lambda: self.hand.at(x, y)))

    def _touch(self, *points):
        self.go_on()
        self.hand.order("/v1/touch", fingers=[list(points)])

    def holds(self, asked, note, there=frozenset()):
        """Whether what a check asks for is so. All of its parts have to be, and what was `there` before does not count."""
        state = self._state()
        if "app" in asked and state["app"]["id"] != asked["app"]:
            return False
        if "answer" in asked and not re.search(asked["answer"], note, re.I):
            return False
        lowest = {"shows": float("inf"), "top": TOP}
        return all(any(middle < lowest[part] and label not in there and re.search(asked[part], label, re.I) for label, middle in self._labels())
                   for part in lowest if part in asked)

    def _labels(self):
        """What can be read, and how far from the top, from 0 to 1: first what can be touched, which comes all at once, and then the
        rest, here and there. Not what is written in a field, which the hand never gives: something that was not sent is not there."""
        width, height = self._state()["size"]

        def told(elements):
            return ((e["label"], (e["frame"][1] + e["frame"][3] / 2) / height) for e in elements)
        yield from told(self._asked(self.hand.controls))
        for y in range(70, int(height), 36):
            for x in (0.2, 0.5, 0.8):
                yield from told(self._asked(lambda: self.hand.at(width * x, y)))


class Bench(prove.Bench):
    """The same runs, with an iPhone in the place of a screen and a browser."""

    def __init__(self, args, *more):
        super().__init__(args, *more)
        self.phone = Phone(args.link, self._go_on)
        #: Whether what is being run has been asked for: from then on, something may be done in the phone.
        self.asked = False

    def look(self, names):
        """Besides, every app of each one. Few people have them all: a recipe is tested with the ones that are there, which is written
        down, and nothing is paid for one without any of its apps."""
        missing = {}
        for name in names:
            troubles = {app: self._trouble(app) for app in dict.fromkeys(say["app"] for say in self.tasks[name]["say"])}
            missing[name] = [app for app, trouble in troubles.items() if trouble]
            self.tasks[name] = here(self.tasks[name], missing[name])
            if not self.tasks[name]["say"]:
                self.shut.add(name)
            if missing[name]:
                told = f"left out: {name}" if name in self.shut else f"{name} without one of its apps"
                print(f"{told}: {'; '.join(filter(None, troubles.values()))}", flush=True)
        kept = self.args.work / MISSING
        prove.save(kept, {**(prove.load(kept) if kept.exists() else {}), **missing})
        if not (left := [name for name in names if name not in self.shut]):
            sys.exit("nothing was run: none of their apps can be tested on this iPhone")
        super().look(left)

    def _trouble(self, app):
        """Why nothing can be tested with it, if it cannot."""
        try:
            self.phone.begin(app)
        except (prove.Shut, Odd) as e:
            return str(e)
        except (prove.NotRun, check.Wrong, OSError) as e:
            sys.exit(f"nothing was run, because it would not count. {e}")

    def run(self, name, with_it, turn):
        # Without an app there is less to ask for than when it was planned.
        return super().run(name, with_it, turn) if self.args.runs or turn < prove.times(self.tasks[name]) else None

    def interrupted(self):
        # Whoever has the phone wants it back.
        self.halt("Interrupted: what was being done in the iPhone was stopped.", now=True)

    def _can_repeat(self):
        # What was asked for may be done, though nobody could say it: somebody would get the message twice.
        return not self.asked

    def _run(self, name, *what, **more):
        self.asked = False
        run = super()._run(name, *what, **more)
        # Whatever it says, and also when it was not run: it is written down, and it is seen on the screen.
        return {**run, "note": without(self._me(name), run["note"])[:300]}

    def _me(self, name):
        return self.args.me.get(self.tasks[name].get("me"), "")

    def _ask(self, app, text):
        self.asked = True
        return super()._ask(app, text)

    def _as_given(self, recipe):
        # The app takes a phone for none of the systems of a computer.
        return {k: v for k, v in recipe.items() if k != "systems"}

    def _open(self, folder, settings, env):
        self._go_on()
        return prove.App(self.args.app, folder, settings, env, self.key, ("phone", "serve", "--link", str(self.args.link)))

    def _do(self, task, say, its, given, folder, settings, debug_port, names):
        # Another number each time, so that the message of before is not taken for this one. The name of whoever has the phone is
        # only in what is asked for: what is written down may go to the repository.
        me = self.args.me.get(task.get("me"), "")
        words = {"code": random.randrange(1000, 10000), "me": me}
        # What is looked at is a pattern, and «Ana» is not «Mañana».
        looked = prove.fill(its["check"], {**words, "me": whole(me)})
        there = self.phone.begin(say["app"], looked)
        # On Linux, its lock would be the one of the app that is installed.
        (folder / "run").mkdir(mode=0o700)
        env = dict(os.environ, XDG_DATA_HOME=str(folder / "data"), XDG_RUNTIME_DIR=str(folder / "run"))
        try:
            with contextlib.closing(self._open(folder, settings, env)) as app:
                names.update(self._known(app, given))
                end, note = self._answered(app, prove.fill(say["text"], words), settings)
                good, is_same = self._came_out(looked, note, there)
                with contextlib.suppress(OSError):
                    (app.data / "last.jpg").write_bytes(app.ask("GET", "/screen"))
        finally:
            # The app keeps for two days what it was asked for, with that name in it, and all this is copied to look at it later. Now it is
            # closed, whatever happened, and writes nothing else.
            for asked in prove.data_of(folder).rglob("conversation*"):
                asked.unlink(missing_ok=True)
        done = {"check": good, "ok": good and end in ("finished", "answered"), "end": end, "note": note}
        return {**done, "same": True, "looked": SAME} if is_same else done

    def _came_out(self, looked, note, there):
        """Whether it is so on the phone, and whether all of it is as before it began. What was done is done: a question without an
        answer is asked again."""
        def seen():
            try:
                is_so = all(self.phone.holds(asked, note) for asked in looked)
                is_new = not there or any(self.phone.holds(asked, note, there) for asked in looked if {"shows", "top"} & asked.keys())
                return is_so and is_new, is_so and not is_new, None
            except (check.Wrong, OSError) as e:
                return False, False, e
        for _ in range(3):
            good, is_same, trouble = prove.settled(seen)
            if not trouble:
                return good, is_same
        raise prove.NotRun(f"what came out could not be read on the iPhone: {trouble}")


def here(task, missing):
    """What of a task can be asked for on an iPhone without those apps. It is another one, and its runs say so in their mark."""
    return {**task, "say": [say for say in task["say"] if say["app"] not in missing], "missing": sorted(missing)} if missing else task


def whole(name):
    """The pattern of that name, and not of a longer word that it is in."""
    return rf"(?<!\w){re.escape(name)}(?!\w)"


def without(me, note):
    """What the app said, without the name of whoever has the phone, whole or in part."""
    for name in (me, *me.split()):
        note = re.sub(whole(name), "{me}", note, flags=re.I) if len(name) > 2 else note
    return note


def options():
    parser = prove.asked_for(__doc__)
    parser.add_argument("--link", type=lambda s: pathlib.Path(s).expanduser().resolve(), default=pathlib.Path(LINK).expanduser(),
                        help="the file that says how to speak with the hand of the iPhone")
    parser.add_argument("--me", action="append", default=[], metavar="APP=NAME",
                        help='who to write to in that app: you, as you are called in it, or somebody who knows. --me "WhatsApp=Ana"')
    parser.add_argument("--bad", action="append", default=[], metavar="RUN",
                        help="one that was not done, as you have seen in its picture: --bad shop-search-with-1")
    parser.add_argument("--good", action="append", default=[], metavar="RUN",
                        help="one that was done, as you have seen in its picture, when what it looked for was there before it began")
    parser.add_argument("--look", action="store_true",
                        help="only open and close the apps of those recipes, without a model and without writing anything in them")
    args = prove.answered_to(parser)
    if any("=" not in line for line in args.me):
        parser.error("--me is 'app = name'")
    args.me = {k.strip(): v.strip() for k, v in (line.split("=", 1) for line in args.me)}
    if wrong := [name for name in (*args.bad, *args.good) if not re.fullmatch(r".+-(with|without)-\d+", name)]:
        parser.error(f"{wrong[0]}: it is not the name of a folder of {args.work / 'runs'}")
    if (args.write or args.bad or args.good) and args.runs != 0:
        parser.error("look first at the last picture of each run, last.jpg, in the folders of runs/. Then, --runs 0 --write")
    return args


def choose(args, recipes, tasks):
    """The ones that can be tested without surprises for whoever has the phone."""
    if args.runs == 0 and (kept := args.work / MISSING).exists():
        # What was tested is looked at, and the phone may not be here any more.
        tasks.update({name: here(tasks[name], missing) for name, missing in prove.load(kept).items() if name in tasks})
    chosen = []
    for recipe in prove.choose(args, recipes, tasks):
        name, task = recipe["name"], tasks[recipe["name"]]
        if args.runs == 0:
            chosen.append(recipe)
        elif "careful" in task and name not in args.only:
            print(f"left out: {name} is only run with its name in --only: {task['careful']}")
        elif "me" in task and not args.me.get(task["me"]):
            print(f'left out: {name} writes to somebody: --me "{task["me"]}=NAME"{", " * ("mine" in task)}{task.get("mine", "")}')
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
        except (prove.NotRun, check.Wrong, OSError) as e:
            print(e, flush=True)
            well = well and isinstance(e, prove.Shut)
    return well


def corrected(record, bad, good):
    """What somebody saw in the picture of a run counts more than what was read in it."""
    runs = prove.lines_of(record)
    for name in (*bad, *good):
        its = [r for r in runs if name == f"{r['recipe']}-{'with' if r['with'] else 'without'}-{r['turn']}"]
        if not its:
            sys.exit(f"there is no run {name} in {record}")
        if name in bad:
            its[-1].update(ok=False, check=False, same=False, looked="somebody saw that it was not done")
        elif its[-1].get("same") and its[-1]["end"] in ("finished", "answered"):
            its[-1].update(ok=True, check=True, looked="somebody saw that it was done")
        else:
            sys.exit(f"--good {name}: that one was seen not to be done. It is only for what was the same before it began")
    record.write_text("".join(json.dumps(run) + "\n" for run in runs), encoding="utf-8")


def main():
    with instead():
        args = options()
        if args.look:
            sys.exit(0 if look(args) else 1)
        if args.bad or args.good:
            corrected(args.work / "runs.jsonl", args.bad, args.good)
        prove.main(args, choose, Bench)


if __name__ == "__main__":
    main()
