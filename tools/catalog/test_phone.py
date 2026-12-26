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
    """In the place of an iPhone and of its hand. An app goes on with the page that it had until somebody closes it."""

    SIZE = [400, 800]

    def __init__(self, *apps):
        self.apps, self.pages, self.front, self.switcher, self.locked = {HOME, *apps}, {}, HOME, False, False
        #: Whether a card of the switcher stays where it is, and the texts that no finger can touch.
        self.stuck, self.only_read = False, False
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

    def elements(self):
        shown = [app for app in self.pages] if self.switcher else self.pages.get(self.front, [])
        return [{"id": f"1.{n}", "role": "Button", "label": label, "frame": [0, 100 + 40 * n, 400, 40], "enabled": True,
                 "selected": False, "secure": False, "lines": False, "search": False} for n, label in enumerate(shown)]

    def asked(self, path, query):
        if path == "/v1/state":
            under = {"id": "*", "name": "", "pid": 0} if self.switcher else None
            return {"app": {"id": self.front, "name": "", "pid": 1}, "under": under, "size": self.SIZE, "scale": 3, "turn": 1,
                    "locked": self.locked, "focus": None}
        if path == "/v1/controls":
            return {"controls": [] if self.only_read else [e for e in self.elements() if query.get("name", "") in e["label"]]}
        y = float(query["y"])
        return {"lineage": [e for e in self.elements() if e["frame"][1] <= y < e["frame"][1] + 40]}

    def told(self, path, body):
        """The code of what goes wrong, if anything does."""
        self.did.append((path, body))
        if path == "/v1/open":
            if body["id"] not in self.apps:
                return "no_app"
            self.front, self.switcher = body["id"], False
            self.pages.setdefault(self.front, ["New message"])
        elif path == "/v1/button":
            self.front, self.switcher = HOME, False
        elif path == "/v1/type":
            self.pages[self.front].append(body["text"])
        elif path == "/v1/touch":
            (_, start, _), *_, (_, end, _) = body["fingers"][0]
            if start > self.SIZE[1] - 10 and end > 200:
                self.switcher = True
            elif self.switcher and end < 100 and not self.stuck:
                # The one that was in front the last time is the first of all.
                self.pages.pop(self.front, None)
                self.front = HOME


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
                      mock.patch.multiple(phone, TO_MOVE=1, A_MOMENT=0, ITS={**phone.ITS, **files}),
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
        self.assertNotIn("Laura", (self.work / "prove/runs.jsonl").read_text(encoding="utf-8"))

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
        self.fake.stuck = True
        run = self.bench().run(RECIPE["name"], True, 0)
        self.assertEqual(run["end"], "not run")
        self.assertIn("did not close", run["note"])
        self.assertEqual(run["requests"], 0)

    def test_nothing_is_done_with_the_phone_locked(self):
        self.fake.locked = True
        run = self.bench().run(RECIPE["name"], True, 0)
        self.assertEqual((run["end"], self.fake.did), ("not run", []))
        self.assertIn("locked", run["note"])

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
        self.assertEqual([path for path, _ in self.fake.did], ["/v1/open", "/v1/touch", "/v1/touch", "/v1/button", "/v1/open"])
        self.assertFalse((self.work / "prove").exists())

    def test_one_that_does_not_close_does_not_go_well(self):
        self.fake.stuck = True
        said, code = self.main("--look")
        self.assertIn("did not close", said)
        self.assertEqual(code, 1)


class WhatToRun(OnAPhone):
    def test_who_to_write_to_has_to_be_said(self):
        said, _ = self.main("--runs=1", "--arms=with")
        self.assertIn("1 runs", said)
        with mock.patch.object(sys, "argv", ["phone.py", "--app", str(self.app()), "--link", str(self.link), "--pending", "--runs=1",
                                             "--work", str(self.work / "other")]):
            with self.assertRaises(SystemExit):
                phone.main()
        self.assertIn('left out: chat-message writes to somebody: --me "Chat=NAME"', self.said.getvalue())

    def test_what_everybody_would_see_is_only_done_if_it_is_named(self):
        self.write([RECIPE], public="it is published in that account")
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
                          ["--bad=chat-message-with-0"], ["--runs=0", "--bad=chat-message"]):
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

    def test_what_somebody_saw_in_its_picture_counts_more_than_what_was_read(self):
        self.three()
        said, code = self.main("--runs=0", "--write", "--bad=chat-message-with-1")
        self.assertIn("it works 2 of 3 times", said)
        recipe, = prove.load(self.pending)["recipes"]
        self.assertIn("2 of 3", recipe["why"])
        # There is only one place where it can fail.
        self.assertNotIn("not_on", recipe)
        self.assertEqual(prove.load(self.catalog)["recipes"], [])

    def test_a_picture_of_nothing_is_said(self):
        self.three()
        with self.assertRaisesRegex(SystemExit, "chat-message-with-7"):
            with mock.patch.object(phone, "options", lambda args=self.options("--runs=0", "--bad=chat-message-with-7"): args):
                phone.main()


class OwnFiles(unittest.TestCase):
    """The ones of the repository."""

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

    def test_the_proof_is_of_what_there_is_now(self):
        tasks = prove.load(phone.ITS["TASKS"])
        for recipe in prove.load(phone.ITS["CATALOG"])["recipes"]:
            marks = [(p["recipe"], p["task"]) for p in recipe["proof"]]
            task = tasks[recipe["name"]]
            self.assertEqual(marks, [(prove.mark(recipe, task), prove.mark(None, task))] * len(marks), recipe["name"])


if __name__ == "__main__":
    unittest.main()
