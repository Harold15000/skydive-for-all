"""Tests of what tests the recipes of an iPhone, without one and without a model:

    python3 -m unittest discover tools/catalog
"""

import contextlib
import http.server
import io
import json
import os
import pathlib
import re
import sys
import tempfile
import threading
import time
import unittest
import urllib.parse
from unittest import mock

import phone
import prove
import test_prove

HOME, CHAT, SHOP = "com.apple.springboard", "com.example.chat", "com.example.shop"
RECIPE = {
    "name": "chat-message",
    "when": "write to {name} on Chat",
    "said": {"en": ["write to {name} on Chat"], "es": ["escribe a {nombre} por Chat"]},
    "app": "Chat",
    "steps": ["open_app Chat", "click {name}, type {text}, and click Send"],
    "tested": "app",
    "sources": ["https://example.org/chat"],
    "why": "needs an iPhone",
}


class Fake:
    """In the place of an iPhone and of its hand. An app goes on with the page that it had until somebody closes it. The switcher is as
    in iOS 27: `controls` finds nothing in it, in its middle there is the last app that was open or, if it was opened from an app, the
    one before it, and from there the home button goes back to that app."""

    SIZE = [400, 800]
    NAMES = {CHAT: "Chat", SHOP: "Shop"}

    def __init__(self, *apps):
        #: What each app that is open shows, the last one first; and the app that the switcher was opened from, if it is.
        self.apps, self.pages, self.front, self.switcher, self.locked = {HOME, *apps}, {}, HOME, None, False
        self.cards = {}
        #: How many times a card of the switcher stays where it is, the texts that no finger can touch, and what an app always shows.
        self.stuck, self.only_read, self.always = 0, False, {}
        #: How many questions have no answer after each order, and how many the home screen takes to come.
        self.mutes, self.mute, self.late, self.leaving = {}, 0, 0, 0
        self.did = []
        fake = self

        class Hand(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def answer(self, status, value):
                body = json.dumps(value).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                if fake.mute:
                    fake.mute -= 1
                    return self.answer(504, {"error": "late", "message": "the phone did not answer in time"})
                path, _, query = self.path.partition("?")
                self.answer(200, fake.asked(path, dict(urllib.parse.parse_qsl(query))))

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                trouble = fake.told(self.path, body)
                self.answer(404 if trouble else 200, {"error": trouble, "message": trouble} if trouble else {"ms": 1})

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Hand)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.link = {"place": "local", "port": self.server.server_address[1], "token": "t"}

    def close(self):
        self.server.shutdown()
        self.server.server_close()

    def url(self, path):
        return f"http://127.0.0.1:{self.link['port']}{path}"

    def in_the_middle(self):
        """The app whose card is there in the switcher."""
        return next(iter([*self.pages][self.switcher != HOME:] or self.pages), None)

    @staticmethod
    def element(n, role, label, frame):
        return {"id": f"1.{n}", "role": role, "label": label, "frame": frame, "enabled": True, "selected": False, "secure": False,
                "lines": False, "search": False}

    def elements(self):
        shown = [*self.always.get(self.front, []), *self.pages.get(self.front, [])]
        return [self.element(n, "Button", label, [0, 100 + 40 * n, 400, 40]) for n, label in enumerate(shown)]

    def asked(self, path, query):
        if path == "/v1/state":
            under = {"id": "*", "name": "", "pid": 0} if self.switcher or self.leaving else None
            self.leaving = max(0, self.leaving - 1)
            return {"app": {"id": self.front, "name": self.NAMES.get(self.front, ""), "pid": 1}, "under": under, "size": self.SIZE, "scale": 3, "turn": 1,
                    "locked": self.locked, "focus": None}
        if path == "/v1/controls":
            shown = [] if self.only_read or self.switcher else self.elements()
            return {"controls": [e for e in shown if query.get("name", "") in e["label"]]}
        y = float(query["y"])
        if self.switcher:
            app = self.in_the_middle()
            return {"lineage": [self.element(0, "Group", self.cards.get(app, self.NAMES.get(app, "")), [60, 130, 280, 600])] if app else []}
        return {"lineage": [e for e in self.elements() if e["frame"][1] <= y < e["frame"][1] + 40]}

    def told(self, path, body):
        """The code of what goes wrong, if anything does."""
        self.did.append((path, body))
        self.mute = self.mutes.get(path, self.mute)
        if path == "/v1/open":
            if body["id"] not in self.apps:
                return "no_app"
            self.front, self.switcher = body["id"], None
            if self.front != HOME:
                self.pages = {self.front: self.pages.pop(self.front, ["New message"]), **self.pages}
        elif path == "/v1/button":
            self.leaving, self.front, self.switcher = self.late, self.switcher if self.switcher in self.pages else HOME, None
        elif path == "/v1/type":
            self.pages[self.front].append(body["text"])
        elif path == "/v1/touch":
            (_, start, _), *_, (_, end, _) = body["fingers"][0]
            if start > self.SIZE[1] - 10 and end > 200:
                self.front, self.switcher = HOME, self.front
            elif self.switcher and end < 100 and self.stuck:
                self.stuck -= 1
            elif self.switcher and end < 100:
                self.pages.pop(self.in_the_middle(), None)


class OnAPhone(unittest.TestCase):
    """With the files of a test in the place of the ones of the repository."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = pathlib.Path(folder.name)
        self.fake = Fake(CHAT, SHOP)
        self.addCleanup(self.fake.close)
        self.link = self.work / "link.json"
        self.link.write_text(json.dumps(self.fake.link), encoding="utf-8")
        self.said = io.StringIO()
        self.catalog, self.pending, self.tasks = (self.work / f"{name}.json" for name in ("catalog", "pending", "tasks"))
        prove.save(self.catalog, {"next": 1, "recipes": []})
        self.write([RECIPE])
        files = {"CATALOG": self.catalog, "PENDING": self.pending, "TASKS": self.tasks}
        for patch in (phone.instead(), mock.patch.multiple(prove, TO_SETTLE=0.3, **files), contextlib.redirect_stdout(self.said),
                      mock.patch.multiple(phone, TO_MOVE=1, A_MOMENT=0, A_PAGE=0, ITS={**phone.ITS, "TO_SETTLE": 0.3, **files}),
                      mock.patch.dict(os.environ, {"SEEN": json.dumps({"end": "finished"})})):
            patch.__enter__()
            self.addCleanup(patch.__exit__, None, None, None)

    def write(self, recipes, **task):
        prove.save(self.pending, {"about": "", "recipes": recipes})
        prove.save(self.tasks, {r["name"]: {**self.task(), **task} for r in recipes})

    def task(self, **told):
        """It writes to somebody, and says so."""
        told = {"result": {"end": "finished", "note": "Sent."}, "finds": RECIPE["name"], "calls": [
            [self.fake.url("/v1/open"), {"id": CHAT}], [self.fake.url("/v1/type"), {"text": "to {me}, test {code}"}]], **told}
        return {"say": [{"in": "en-US", "text": json.dumps(told), "app": CHAT, "expect": "test {code}"}], "me": "Chat",
                "check": [{"app": "{app}", "shows": "{expect}"}]}

    def app(self):
        app = self.work / "app"
        app.write_text(test_prove.APP.replace("SYSTEM", "iphone").format(python=sys.executable), encoding="utf-8")
        app.chmod(0o755)
        return app

    def options(self, *more, me="Chat=Laura Gil"):
        called = ["phone.py", "--app", str(self.app()), "--link", str(self.link), "--work", str(self.work / "prove"), "--pending",
                  "--port", str(test_prove.free_port()), *([f"--me={me}"] if me else []), *more]
        with mock.patch.object(sys, "argv", called):
            return phone.options()

    def bench(self, *more, **others):
        args = self.options(*more, **others)
        args.work.mkdir(exist_ok=True)
        recipes = [dict(r, id=f"f{n}") for n, r in enumerate(prove.load(self.pending)["recipes"])]
        with mock.patch.dict(os.environ, {"OPENAI_API_KEY": "none"}):
            return phone.Bench(args, recipes, prove.tasks_of("iphone"), args.work / "runs.jsonl")

    def main(self, *more):
        """The lines that it says, and whether it goes well."""
        args = self.options(*more)
        with (mock.patch.object(phone, "options", lambda: args), mock.patch.object(prove, "ask_openai", lambda _: True),
              mock.patch.dict(os.environ, {"OPENAI_API_KEY": "none"}), self.assertRaises(SystemExit) as end):
            phone.main()
        return self.said.getvalue(), end.exception.code


class ARun(OnAPhone):
    def test_what_was_asked_for_is_seen_on_the_phone(self):
        run = self.bench().run(RECIPE["name"], True, 0)
        kept = {k: run[k] for k in ("ok", "end", "note", "given", "requests", "usd", "system")}
        self.assertEqual(kept, {"ok": True, "end": "finished", "note": "Sent.", "given": [RECIPE["name"]], "requests": 1, "usd": 0.005,
                                "system": "iphone"})
        self.assertEqual(self.bench().run(RECIPE["name"], False, 0)["given"], [])

    def test_the_app_is_opened_for_that_phone_and_with_its_recipes(self):
        bench = self.bench()
        bench.run(RECIPE["name"], True, 0)
        kept = self.work / "prove/runs/chat-message-with-0"
        self.assertEqual(prove.lines_of(kept / "started.jsonl"), [{"with": ["phone", "serve", "--link", str(self.link)]}])
        self.assertTrue((kept / "last.jpg").exists())
        folder, *_ = bench.lanes.get()
        # What says of which systems it is would leave it out: a phone is none of them.
        self.assertNotIn("systems", prove.load(folder / "recipes.json")["recipes"][0])
        settings = (kept / f"{prove.NAME}.conf").read_text(encoding="utf-8")
        self.assertIn("catalog = yes", settings)
        self.assertNotIn("blocked_apps", settings)

    def test_each_message_is_another_one_and_nobodys_name_is_written_down(self):
        bench = self.bench()
        runs = [bench.run(RECIPE["name"], True, turn) for turn in range(2)]
        sent = [body["text"] for path, body in self.fake.did if path == "/v1/type"]
        self.assertEqual(len(set(sent)), 2)
        for text in sent:
            self.assertRegex(text, r"^to Laura Gil, test \d{4}$")
        # In the record, and in the reason that could go to the repository, the sentence is as it is in its file.
        self.assertIn("to {me}, test {code}", runs[0]["text"])
        # Nor in what the app writes, that is kept to look at it later. Also when nobody can say how it ended.
        with mock.patch.object(prove.Bench, "_answered", side_effect=prove.NotRun("stopped")):
            self.bench().run(RECIPE["name"], True, 2)
        files = [file for file in (self.work / "prove").rglob("*") if file.is_file()]
        self.assertIn(self.work / f"prove/runs/{RECIPE['name']}-with-0/last.jpg", files)
        self.assertEqual([str(file) for file in files if b"Laura" in file.read_bytes()], [])

    def test_what_was_not_sent_is_not_done(self):
        self.write([RECIPE], say=self.task(calls=[[self.fake.url("/v1/open"), {"id": CHAT}]])["say"])
        run = self.bench().run(RECIPE["name"], True, 0)
        self.assertEqual((run["ok"], run["check"], run["end"]), (False, False, "finished"))

    def test_it_begins_with_the_app_closed(self):
        # Where it was left would be the beginning of the next one: what was looked for would be there already.
        self.fake.told("/v1/open", {"id": CHAT})
        self.fake.told("/v1/type", {"text": "test"})
        self.write([RECIPE], say=[{**self.task(calls=[[self.fake.url("/v1/open"), {"id": CHAT}]])["say"][0], "expect": "test"}])
        self.assertFalse(self.bench().run(RECIPE["name"], True, 0)["ok"])

    def test_one_that_does_not_close_is_not_measured(self):
        self.fake.stuck = 9
        run = self.bench().run(RECIPE["name"], True, 0)
        self.assertEqual(run["end"], "not run")
        self.assertIn("did not close", run["note"])
        self.assertEqual(run["requests"], 0)

    def test_nothing_is_done_with_the_phone_locked(self):
        self.fake.locked = True
        run = self.bench().run(RECIPE["name"], True, 0)
        self.assertEqual((run["end"], self.fake.did), ("not run", []))
        self.assertIn("locked", run["note"])

    def test_the_card_of_that_app_is_the_one_that_goes(self):
        # With more of them open, another one takes its place, and there are as many as before.
        for app in (SHOP, "com.example.third", HOME):
            self.fake.apps.add(app)
            self.fake.told("/v1/open", {"id": app})
        self.assertTrue(self.bench().run(RECIPE["name"], True, 0)["ok"])

    def test_nothing_is_closed_if_its_card_is_not_the_one_in_the_middle(self):
        self.fake.told("/v1/open", {"id": SHOP})
        self.fake.cards = {CHAT: "Shop"}
        with self.assertRaisesRegex(prove.NotRun, "not in the middle"):
            phone.Phone(self.link).begin(CHAT)
        self.assertEqual((set(self.fake.pages), self.fake.front, self.fake.switcher), ({CHAT, SHOP}, HOME, None))

    def test_one_whose_name_begins_as_its_name_is_another(self):
        self.fake.NAMES = {CHAT: "Chat", SHOP: "Chat Maps"}
        self.fake.told("/v1/open", {"id": SHOP})
        phone.Phone(self.link).begin(CHAT)
        self.assertEqual(list(self.fake.pages), [SHOP])

    def test_one_without_a_name_is_said_so(self):
        self.fake.NAMES = {}
        with self.assertRaisesRegex(prove.NotRun, "called"):
            phone.Phone(self.link).begin(CHAT)

    def test_it_waits_for_a_hand_that_is_late(self):
        # An app that opens keeps the phone busy.
        self.fake.mutes = {"/v1/open": 2, "/v1/touch": 1}
        phone.Phone(self.link).begin(CHAT)
        self.assertEqual(self.fake.pages, {})

    def test_whoever_wants_the_phone_back_does_not_wait_for_what_goes_before(self):
        self.fake.late = 9999
        bench, runs = self.bench(), []
        with mock.patch.object(phone, "TO_MOVE", 20):
            lane = threading.Thread(target=lambda: runs.append(bench.run(RECIPE["name"], True, 0)))
            lane.start()
            while not any(path == "/v1/button" for path, _ in self.fake.did):
                time.sleep(0.01)
            bench.interrupted()
            did = len(self.fake.did)
            lane.join(5)
            self.assertFalse(lane.is_alive())
        self.assertEqual((len(self.fake.did), runs[0]["note"]), (did, bench.stop))

    def test_it_begins_from_the_home_screen(self):
        self.fake.late = 3
        phone.Phone(self.link).begin(CHAT)
        self.assertEqual(self.fake.leaving, 0, "it did not wait for it")

    def test_a_task_that_went_wrong_is_not_done_whatever_is_seen(self):
        self.write([RECIPE], say=self.task(result={"end": "failed", "note": "I could not."})["say"])
        run = self.bench().run(RECIPE["name"], True, 0)
        self.assertEqual((run["ok"], run["check"], run["end"]), (False, True, "failed"))

    def test_it_is_looked_at_who_it_was_for(self):
        # Another chat was open: the words are on the screen, and the name is not.
        self.write([RECIPE], check=[{"app": "{app}", "shows": "{expect}"}, {"shows": "{me}"}],
                   say=self.task(calls=[[self.fake.url("/v1/open"), {"id": CHAT}], [self.fake.url("/v1/type"), {"text": "test {code}"}]])["say"])
        for others, ok in (["Laura (work)"], False), (["Laura (me)"], True):
            self.fake.always = {CHAT: others}
            self.assertEqual(self.bench(me="Chat=Laura (me)").run(RECIPE["name"], True, 0)["ok"], ok, others)

    def test_the_name_is_a_whole_one_and_on_top(self):
        # «Ana» is in «Mañana», in «Mariana», and in the row of her chat, with the one of somebody else in front.
        self.write([RECIPE], check=[{"app": "{app}", "shows": "{expect}"}, {"top": "{me}"}],
                   say=self.task(calls=[[self.fake.url("/v1/open"), {"id": CHAT}], [self.fake.url("/v1/type"), {"text": "test {code}"}]])["say"])
        for shown, ok in ((["Mariana"], False), (["Mañana a las 9:00"], False), (["Pedro", "", "", "Ana, see you"], False), (["Ana, online"], True)):
            self.fake.always = {CHAT: shown}
            self.assertEqual(self.bench(me="Chat=Ana").run(RECIPE["name"], True, 0)["ok"], ok, shown)

    def test_nobodys_name_is_in_what_it_said_either(self):
        for result, end in ({"end": "finished"}, "finished"), ({"end": "failed", "reason": "modelFailed"}, "not run"):
            self.write([RECIPE], say=self.task(result={**result, "note": "I wrote to Laura Gil. LAURA has it."})["say"])
            run = self.bench().run(RECIPE["name"], True, 0)
            self.assertEqual(run["end"], end)
            self.assertTrue(run["note"].endswith("I wrote to {me}. {me} has it."), run["note"])

    def test_one_that_ended_because_of_the_phone_says_nothing_about_the_recipe(self):
        # The app tells it with words, and the reason is only in what it writes down.
        for reason in ("sessionLocked", "streamStalled"):
            self.write([RECIPE], say=self.task(result={"end": "stopped", "note": "The iPhone is locked."}, ended={"reason": reason})["say"])
            run = self.bench().run(RECIPE["name"], True, 0)
            self.assertEqual(run["end"], "not run", reason)
            self.assertIn("The iPhone is locked.", run["note"])

    def test_one_that_takes_too_long_is_stopped(self):
        # Nobody waits for it any more, and it would go on in the phone. The app takes that for somebody who stops it, and it is not.
        self.write([RECIPE], say=self.task(instead={"ok": False, "error": "timeout", "message": "The task goes on."},
                                           ended={"reason": "cancelledByUser"})["say"])
        bench = self.bench()
        run = bench.run(RECIPE["name"], True, 0)
        self.assertEqual((run["ok"], run["end"], bench.stop), (False, "timeout", None))
        self.assertEqual(len(prove.lines_of(self.work / "prove/runs/chat-message-with-0/stopped.jsonl")), 1)

    def test_what_was_already_there_is_not_what_was_asked_for(self):
        # The first page of a shop has what was looked for the last time, so the second run would find it there without doing anything.
        self.fake.always = {CHAT: ["test 1234", "Pause"]}
        opens, writes = self.task(calls=[[self.fake.url("/v1/open"), {"id": CHAT}]]), self.task()
        for task, is_done in ((opens, False), (writes, True)):
            with self.subTest(is_done=is_done):
                self.write([RECIPE], say=[{**task["say"][0], "expect": "test"}], check=[{"app": "{app}"}, {"shows": "{expect}"}, {"shows": "pause"}])
                run = self.bench().run(RECIPE["name"], True, 0)
                self.assertEqual((run["end"], run["check"], run["ok"], run.get("same", False)), ("finished", is_done, is_done, not is_done))
                self.assertEqual("--good" in prove.line_of(run), not is_done, "whoever sees its picture can tell")

    def sent(self):
        return [body["text"] for path, body in self.fake.did if path == "/v1/type"]

    def test_what_it_did_in_the_phone_is_never_done_twice(self):
        # Whatever goes wrong once it was asked for: that nobody can say what came out, or that the app closes.
        for mutes, told, why in ({"/v1/type": 9999}, {}, "could not be read"), ({}, {"closes": True}, ""):
            with self.subTest(told):
                self.fake.did.clear()
                self.fake.mutes, self.fake.mute = mutes, 0
                self.write([RECIPE], say=self.task(**told)["say"])
                run = self.bench().run(RECIPE["name"], True, 0)
                self.assertEqual((run["end"], len(self.sent())), ("not run", 1))
                self.assertIn(why, run["note"])

    def test_what_went_wrong_before_asking_is_tried_again(self):
        self.fake.stuck = 1
        self.assertTrue(self.bench().run(RECIPE["name"], True, 0)["ok"])
        self.assertEqual(len(self.sent()), 1)

    def test_the_hand_is_asked_again_when_it_does_not_answer(self):
        self.fake.mutes = {"/v1/type": 2}
        self.assertTrue(self.bench().run(RECIPE["name"], True, 0)["ok"])

    def test_whoever_has_the_phone_gets_it_back_at_once(self):
        self.write([RECIPE], say=self.task(lasts=20)["say"])
        bench, runs, began = self.bench(), [], time.monotonic()
        lane = threading.Thread(target=lambda: runs.append(bench.run(RECIPE["name"], True, 0)))
        lane.start()
        while not self.sent():
            time.sleep(0.01)
        bench.interrupted()
        lane.join()
        self.assertLess(time.monotonic() - began, 15)
        self.assertEqual((runs[0]["end"], runs[0]["note"]), ("not run", bench.stop))
        self.assertIn("nterrupted", bench.stop)

    def test_an_app_that_is_not_there_leaves_out_its_recipe_and_not_the_others(self):
        self.write([RECIPE, {**RECIPE, "name": "other", "when": "another"}])
        tasks = prove.load(self.tasks)
        tasks[RECIPE["name"]]["say"][0]["app"] = "com.example.nobody"
        prove.save(self.tasks, tasks)
        bench = self.bench()
        self.assertIn("com.example.nobody is not on this iPhone", bench.run(RECIPE["name"], True, 0)["note"])
        self.assertIsNone(bench.run(RECIPE["name"], True, 1))
        self.assertTrue(bench.run("other", True, 0)["ok"])


class WhatIsSeen(OnAPhone):
    def test_also_a_text_that_nobody_can_touch(self):
        its = phone.Phone(self.link)
        self.fake.told("/v1/open", {"id": CHAT})
        self.fake.told("/v1/type", {"text": "Ulán Bator"})
        for self.fake.only_read in (False, True):
            self.assertTrue(its.holds({"app": CHAT, "shows": "ulán b"}, ""))
            self.assertFalse(its.holds({"app": CHAT, "shows": "lima"}, ""))
            self.assertFalse(its.holds({"app": SHOP, "shows": "ulán b"}, ""), "it is another app that is in front")

    def test_what_it_answered_can_be_looked_at_too(self):
        its = phone.Phone(self.link)
        self.assertTrue(its.holds({"answer": "12.50 €"}, "It is 12.50 €."))
        self.assertFalse(its.holds({"answer": "12.50 €"}, "Done."))

    def test_a_phone_that_was_locked_meanwhile_says_nothing_about_the_recipe(self):
        self.fake.locked = True
        with self.assertRaisesRegex(prove.NotRun, "locked"):
            phone.Phone(self.link).holds({"app": CHAT}, "")


class TheLook(OnAPhone):
    """Before any of it is paid for."""

    def test_it_says_which_apps_can_be_tested_and_writes_nothing(self):
        self.write([RECIPE, {**RECIPE, "name": "other", "when": "another"}])
        tasks = prove.load(self.tasks)
        tasks["other"]["say"].append({**tasks["other"]["say"][0], "app": "com.example.nobody"})
        prove.save(self.tasks, tasks)
        said, code = self.main("--look")
        self.assertEqual(said.splitlines(), [f"{CHAT}: it opens and closes", "com.example.nobody is not on this iPhone"])
        self.assertEqual(code, 0)
        # Each one once, whichever the recipes that need it.
        self.assertEqual([path for path, _ in self.fake.did], ["/v1/open", "/v1/button", "/v1/touch", "/v1/touch", "/v1/button", "/v1/open"])
        self.assertFalse((self.work / "prove").exists())

    def test_a_hand_that_does_not_answer_does_not_go_well(self):
        self.fake.mutes = {"/v1/open": 9999}
        said, code = self.main("--look")
        self.assertIn("did not answer in time", said)
        self.assertEqual(code, 1)

    def test_one_that_does_not_close_does_not_go_well(self):
        self.fake.stuck = 9
        said, code = self.main("--look")
        self.assertIn("did not close", said)
        self.assertEqual(code, 1)

    def test_before_paying_it_is_not_kept_as_one_of_the_runs(self):
        bench = self.bench()
        bench.run(RECIPE["name"], False, 0)
        kept = self.work / "prove/runs/chat-message-without-0"
        (kept / "last.jpg").write_text("the one that counts", encoding="utf-8")
        bench.look([RECIPE["name"]])
        self.assertEqual((kept / "last.jpg").read_text(encoding="utf-8"), "the one that counts")

    def test_a_recipe_is_tested_with_the_apps_that_are_there(self):
        # Nobody has all the ones where a film can be looked for.
        for apps in ([CHAT, "com.example.nobody"], ["com.example.nobody", CHAT]):
            with self.subTest(apps):
                self.fake.did.clear()
                self.write([RECIPE], say=[{**self.task()["say"][0], "app": app} for app in apps])
                said, _ = self.main("--runs=2", "--arms=with")
                self.assertIn("chat-message without one of its apps: com.example.nobody is not on this iPhone", said)
                runs = prove.lines_of(self.work / "prove/runs.jsonl")[-2:]
                self.assertEqual([(run["turn"], run["ok"]) for run in runs], [(0, True), (1, True)])
                opened = [body["id"] for path, body in self.fake.did if path == "/v1/open"]
                self.assertEqual(opened.count("com.example.nobody"), 1, "it is known before anything is asked for")

    def test_an_app_that_does_not_close_does_not_stop_the_others(self):
        self.fake.stuck = 1
        calls = [[self.fake.url("/v1/open"), {"id": SHOP}], [self.fake.url("/v1/type"), {"text": "to {me}, test {code}"}]]
        self.write([RECIPE], say=[self.task()["say"][0], {**self.task(calls=calls)["say"][0], "app": SHOP}])
        said, _ = self.main("--runs=1", "--arms=with")
        self.assertIn("chat-message without one of its apps: com.example.chat did not close in the apps switcher", said)
        self.assertEqual([run["ok"] for run in prove.lines_of(self.work / "prove/runs.jsonl")], [True])

    def test_nothing_is_paid_for_what_is_not_asked(self):
        say = self.task()["say"][0]
        self.write([RECIPE], say=[say, *[{**say, "app": "com.example.nobody"}] * 4])
        self.main("--arms=with")
        self.assertEqual([run["turn"] for run in prove.lines_of(self.work / "prove/runs.jsonl")], [0, 1, 2])

    def test_one_without_any_of_its_apps_does_not_stop_the_others(self):
        self.write([RECIPE, {**RECIPE, "name": "other", "when": "another"}])
        tasks = prove.load(self.tasks)
        tasks["other"]["say"][0]["app"] = "com.example.nobody"
        prove.save(self.tasks, tasks)
        said, _ = self.main("--arms=with")
        self.assertIn("left out: other: com.example.nobody is not on this iPhone", said)
        self.assertEqual({run["recipe"] for run in prove.lines_of(self.work / "prove/runs.jsonl")}, {RECIPE["name"]})
        self.assertRegex(said, r"\?      other +tested 0 times")

    def test_with_none_of_the_apps_nothing_is_run(self):
        self.fake.apps.discard(CHAT)
        said, code = self.main("--runs=1", "--arms=with")
        self.assertIn("com.example.chat is not on this iPhone", said)
        self.assertEqual(code, "nothing was run: none of their apps can be tested on this iPhone")


class WhatToRun(OnAPhone):
    def test_who_to_write_to_has_to_be_said(self):
        said, _ = self.main("--runs=1", "--arms=with")
        self.assertIn("1 runs: about 0.03 USD, of --budget 1", said)
        # There are pictures of a phone in it.
        self.assertEqual((self.work / "prove/.gitignore").read_text(encoding="utf-8"), "*\n")
        with mock.patch.object(sys, "argv", ["phone.py", "--app", str(self.app()), "--link", str(self.link), "--pending", "--runs=1",
                                             "--work", str(self.work / "other")]):
            with self.assertRaises(SystemExit):
                phone.main()
        self.assertIn('left out: chat-message writes to somebody: --me "Chat=NAME"\n', self.said.getvalue())

    def test_it_says_when_only_ones_own_address_is_of_use(self):
        self.write([RECIPE], mine="your own address")
        args = self.options("--runs=1", me=None)
        self.assertEqual(phone.choose(args, [RECIPE], prove.tasks_of("iphone")), [])
        self.assertIn('--me "Chat=NAME", your own address\n', self.said.getvalue())

    def test_what_everybody_would_see_is_only_done_if_it_is_named(self):
        self.write([RECIPE], careful="it is published in that account")
        said, _ = self.main("--runs=1", "--arms=with")
        self.assertIn("left out: chat-message is only run with its name in --only: it is published in that account", said)
        self.assertEqual(self.fake.did, [])
        self.main("--runs=1", "--arms=with", "--only=chat-message")
        self.assertIn("/v1/type", [path for path, _ in self.fake.did])

    def test_an_app_remembers_so_the_same_one_does_not_always_go_first(self):
        args = self.options()
        jobs = prove.plan(args, [RECIPE], prove.tasks_of("iphone"))
        self.assertEqual([(turn, with_it) for _, with_it, turn in jobs],
                         [(0, True), (0, False), (1, False), (1, True), (2, True), (2, False)])

    def test_the_options(self):
        self.assertEqual(self.options().me, {"Chat": "Laura Gil"})
        self.assertEqual(self.options().where, {"system": "iphone", "model": prove.MODEL, "tier": "standard"})
        with contextlib.redirect_stderr(io.StringIO()):
            for wrong in (["--me=Laura"], ["--arms=both"], ["--write"], ["--write", "--runs=3"], ["--set=budget_usd = 9"],
                          ["--bad=chat-message-with-0"], ["--runs=0", "--bad=chat-message"],
                          ["--good=chat-message-with-0"], ["--runs=0", "--good=chat-message"]):
                with self.assertRaises(SystemExit, msg=wrong):
                    self.options(*wrong)


class WhatComesOut(OnAPhone):
    def three(self):
        """It takes one request less with it: the pretend app says how many."""
        self.write([RECIPE], say=[self.task(log=[{"event": "request_sent"}])["say"][0]])
        record = self.bench()
        for with_it in (True, False):
            for turn in range(3):
                run = record.run(RECIPE["name"], with_it, turn)
                assert run["ok"], run
        self.fewer()

    def fewer(self):
        runs = prove.lines_of(self.work / "prove/runs.jsonl")
        (self.work / "prove/runs.jsonl").write_text(
            "".join(json.dumps({**r, "requests": 2 if r["with"] else 4}) + "\n" for r in runs), encoding="utf-8")

    def test_a_proven_one_goes_to_the_catalog_of_the_phone(self):
        self.three()
        said, code = self.main("--runs=0", "--write")
        self.assertIn("proven chat-message", said)
        self.assertEqual(code, 0)
        recipe, = prove.load(self.catalog)["recipes"]
        self.assertEqual(recipe["id"], "f1")
        self.assertEqual([p["system"] for p in recipe["proof"]], ["iphone"])
        self.assertLessEqual({"systems", "not_on", "why"} & set(recipe), set())
        self.assertEqual(prove.load(self.pending)["recipes"], [])

    def test_the_apps_that_were_not_there_are_written_down(self):
        self.write([RECIPE], say=[{**self.task()["say"][0], "app": app} for app in (CHAT, "com.example.nobody")])
        self.main("--runs=3")
        self.fewer()
        # The iPhone is not needed any more, and what it did not have is still known.
        said, code = self.main("--runs=0", "--write")
        self.assertIn("proven chat-message", said)
        (recipe,), task = prove.load(self.catalog)["recipes"], prove.load(self.tasks)[RECIPE["name"]]
        proof, = recipe["proof"]
        self.assertEqual(proof["missing"], ["com.example.nobody"])
        self.assertEqual(proof["task"], prove.mark(None, phone.here(task, proof["missing"])))
        self.assertNotEqual(proof["task"], prove.mark(None, task))

    def test_what_somebody_saw_in_its_picture_counts_more_than_what_was_read(self):
        self.three()
        said, code = self.main("--runs=0", "--write", "--bad=chat-message-with-1")
        self.assertIn("it works 2 of 3 times", said)
        recipe, = prove.load(self.pending)["recipes"]
        self.assertIn("2 of 3", recipe["why"])
        # There is only one place where it can fail.
        self.assertNotIn("not_on", recipe)
        self.assertEqual(prove.load(self.catalog)["recipes"], [])
        record = prove.lines_of(self.work / "prove/runs.jsonl")
        self.assertEqual([(r["with"], r["turn"]) for r in record if not r["ok"]], [(True, 1)])

    def test_of_two_with_the_same_name_the_picture_is_of_the_last_one(self):
        self.three()
        record = self.work / "prove/runs.jsonl"
        runs = prove.lines_of(record)
        record.write_text("".join(json.dumps(r) + "\n" for r in [runs[0], *runs]), encoding="utf-8")
        self.main("--runs=0", "--bad=chat-message-with-0")
        self.assertEqual([n for n, r in enumerate(prove.lines_of(record)) if not r["ok"]], [1])

    def test_somebody_can_say_that_one_that_nobody_could_tell_was_done(self):
        self.three()
        record = self.work / "prove/runs.jsonl"
        runs = prove.lines_of(record)
        for run in runs[:2]:
            run.update(ok=False, check=False)
        runs[1].update(same=True, looked="nobody could tell")
        record.write_text("".join(json.dumps(r) + "\n" for r in runs), encoding="utf-8")
        name, other = (f"chat-message-{'with' if r['with'] else 'without'}-{r['turn']}" for r in (runs[1], runs[0]))
        self.main("--runs=0", f"--good={name}")
        self.assertEqual([n for n, r in enumerate(prove.lines_of(record)) if not r["ok"]], [0])
        # Not of one that was seen not to be done.
        with self.assertRaisesRegex(SystemExit, other):
            with mock.patch.object(phone, "options", lambda args=self.options("--runs=0", f"--good={other}"): args):
                phone.main()

    def test_one_that_nobody_could_tell_without_it_does_not_prove_the_recipe(self):
        # As many requests with it as without it: only that one makes it look better than having none.
        self.write([RECIPE], say=[self.task(log=[{"event": "request_sent"}])["say"][0]])
        bench = self.bench()
        for with_it in (True, False):
            for turn in range(3):
                assert bench.run(RECIPE["name"], with_it, turn)["ok"]
        record = self.work / "prove/runs.jsonl"
        runs = [{**r, "seconds": 9} for r in prove.lines_of(record)]
        runs[-1].update(ok=False, check=False, same=True, looked=phone.SAME)
        record.write_text("".join(json.dumps(r) + "\n" for r in runs), encoding="utf-8")
        said, _ = self.main("--runs=0", "--write")
        self.assertRegex(said, r"\?      chat-message +tested 2 times without it, and it takes 3")
        self.assertEqual(prove.load(self.catalog)["recipes"], [])
        # Once somebody has seen that it was not done, it counts.
        self.assertIn("proven chat-message", self.main("--runs=0", "--bad=chat-message-without-2")[0])

    def test_a_picture_of_nothing_is_said(self):
        self.three()
        with self.assertRaisesRegex(SystemExit, "chat-message-with-7"):
            with mock.patch.object(phone, "options", lambda args=self.options("--runs=0", "--bad=chat-message-with-7"): args):
                phone.main()


class OwnFiles(unittest.TestCase):
    """The ones of the repository."""

    def test_what_is_of_a_phone_does_not_stay_in_the_tool_of_a_computer(self):
        was = {name: getattr(prove, name) for name in phone.ITS}
        with phone.instead():
            self.assertEqual({name: getattr(prove, name) for name in phone.ITS}, phone.ITS)
        self.assertEqual({name: getattr(prove, name) for name in phone.ITS}, was)

    def test_every_recipe_has_a_task_that_can_be_tested(self):
        catalog, pending, tasks = (prove.load(phone.ITS[name]) for name in ("CATALOG", "PENDING", "TASKS"))
        recipes = catalog["recipes"] + pending["recipes"]
        names, when = [r["name"] for r in recipes], [r["when"] for r in recipes]
        self.assertEqual(sorted(names), sorted(tasks))
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual(len(when), len(set(when)), "by it the tool knows which one the app gave")
        for recipe in pending["recipes"]:
            self.assertTrue(recipe["why"] and recipe["steps"] and recipe["sources"], recipe["name"])
        for name, task in tasks.items():
            with self.subTest(name):
                # A key with a mistake would be a check that nobody does.
                self.assertLessEqual(set(task), phone.OF_A_TASK)
                for check in task["check"]:
                    self.assertTrue(set(check) and set(check) <= phone.OF_A_CHECK, check)
                for turn in range(len(task["say"])):
                    say, its = prove.asked(task, turn)
                    self.assertLessEqual(set(re.findall(r"\{([a-z]+)\}", say["text"] + json.dumps(its))), {"me", "code"})
                    self.assertEqual("{me}" in say["text"], "me" in task)
                    # What it looks for is in every place where a new one is asked for, so that the one of before is not taken for it.
                    self.assertEqual("{code}" in say["text"], "{code}" in say["expect"])
                    re.compile(say["expect"])
                self.assertGreaterEqual(len({say["in"] for say in task["say"]}), 3)

    def test_what_cannot_be_undone_is_only_done_if_it_is_named(self):
        tasks = prove.load(phone.ITS["TASKS"])
        self.assertEqual({name for name, task in tasks.items() if "careful" in task}, {"ride", "social-post"})
        # What a car costs is asked for, and not a car.
        for say in tasks["ride"]["say"]:
            self.assertRegex(say["text"], r"^(¿Cuánto cuesta|How much is|Combien coûte) ")

    def test_a_message_is_looked_at_with_the_name_of_who_it_is_for(self):
        for name, task in prove.load(phone.ITS["TASKS"]).items():
            if name.endswith("-message"):
                self.assertTrue(any("top" in check for check in task["check"]), name)

    def test_the_proof_is_of_what_there_is_now(self):
        tasks = prove.load(phone.ITS["TASKS"])
        for recipe in prove.load(phone.ITS["CATALOG"])["recipes"]:
            for proof in recipe["proof"]:
                task = phone.here(tasks[recipe["name"]], proof.get("missing", []))
                self.assertEqual((proof["recipe"], proof["task"]), (prove.mark(recipe, task), prove.mark(None, task)), recipe["name"])


if __name__ == "__main__":
    unittest.main()
