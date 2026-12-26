"""Tests of what decides whether a recipe goes out, without a browser or a model:

    python3 -m unittest discover tools/catalog
"""

import argparse
import base64
import contextlib
import copy
import datetime
import hashlib
import http.server
import io
import json
import os
import pathlib
import plistlib
import re
import shlex
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
from unittest import mock

import browser
import prove

RECIPE = {
    "name": "open-files",
    "when": "open the {place} files",
    "said": {"en": ["open my files"], "es": ["abre mis archivos"]},
    "steps": ["key mod+l", "type {place}\\n"],
    "tested": "site",
    "sources": ["https://example.org/keys"],
    "why": "not tested yet",
}
TASK = {"say": [{"in": "en-US", "text": "Open my files."}], "check": [{"url": "files"}]}
WHERE = {"system": "linux", "model": "m", "tier": "standard"}


def run(with_it, turn=0, recipe=RECIPE, **more):
    """One that went well: quicker with the recipe."""
    return {
        "recipe": recipe["name"], "with": with_it, "turn": turn, "mark": prove.mark(recipe if with_it else None, TASK),
        **WHERE, "app": "0.2.1", "in": "en-US", "note": "", "usd": 0.01, "urls": [],
        "date": "2026-12-23", "text": "Open my files.", "ok": True, "end": "finished", "requests": 2 if with_it else 4,
        "seconds": 5.0 if with_it else 9.0, "given": [recipe["name"]] if with_it else [], **more,
    }


def three(with_it, **more):
    return [run(with_it, turn, **more) for turn in range(3)]


class Verdict(unittest.TestCase):
    def test_three_clean_runs_that_are_better_than_none_prove_it(self):
        proof, _, _ = prove.verdict(RECIPE, TASK, three(True) + three(False), WHERE)
        self.assertEqual(proof, {
            **WHERE, "app": "0.2.1", "date": "2026-12-23", "recipe": prove.mark(RECIPE, TASK), "task": prove.mark(None, TASK),
            "with": {"runs": 3, "wins": 3, "requests": 2, "seconds": 5.0},
            "without": {"runs": 3, "wins": 3, "requests": 4, "seconds": 9.0},
        })

    def test_a_single_failure_is_enough_to_leave_it_out(self):
        runs = three(True) + [run(True, 3, ok=False)] + three(False)
        proof, why, enough = prove.verdict(RECIPE, TASK, runs, WHERE)
        self.assertIsNone(proof)
        self.assertIn("3 of 4", why)
        self.assertTrue(enough)

    def test_one_that_changes_nothing_is_left_out(self):
        proof, why, enough = prove.verdict(RECIPE, TASK, three(True, requests=4, seconds=8.9) + three(False), WHERE)
        self.assertIsNone(proof)
        self.assertIn("no better than having none", why)
        self.assertTrue(enough)

    def test_better_is_one_request_less_or_15_per_cent_quicker(self):
        for requests, seconds, enough in ((3, 9.0, True), (3.5, 9.0, False), (4, 7.6, True), (4, 7.7, False), (5, 1.0, False)):
            with_it = {"runs": 3, "wins": 3, "requests": requests, "seconds": seconds}
            self.assertIs(prove.better(with_it, {"runs": 3, "wins": 3, "requests": 4, "seconds": 9.0}), enough, with_it)

    def test_it_has_to_be_found_by_what_was_said(self):
        proof, why, enough = prove.verdict(RECIPE, TASK, three(True, given=[]) + three(False), WHERE)
        self.assertIsNone(proof)
        self.assertIn("Open my files.", why)
        self.assertTrue(enough)

    def test_it_takes_three_of_each_to_say_anything(self):
        for runs, why in ((three(True)[:2] + three(False), "2 times with it"), (three(True), "0 times without it")):
            self.assertEqual(prove.verdict(RECIPE, TASK, runs, WHERE), (None, f"tested {why}, and it takes 3", False))
        # Neither to leave it out: one that fails or is not found could be anything.
        for more in ({"ok": False}, {"given": []}):
            proof, _, enough = prove.verdict(RECIPE, TASK, three(True)[:1] + [run(True, 1, **more)] + three(False), WHERE)
            self.assertEqual((proof, enough), (None, False))

    def test_each_sentence_of_the_task_has_to_be_asked(self):
        # By its number: with the date in it, it is another text each month.
        task = dict(TASK, say=[{"in": "en-US", "text": "Open the files of {month}."}, {"in": "es-ES", "text": "Abre mis archivos."}])
        marks = {with_it: prove.mark(RECIPE if with_it else None, task) for with_it in (True, False)}
        runs = [{**r, "mark": marks[r["with"]], "text": "Open the files of May."} for r in three(True) + three(False)]
        self.assertIsNotNone(prove.verdict(RECIPE, task, runs, WHERE)[0])
        for turn, run in enumerate(runs[:3]):
            run["turn"] = turn * 2
        self.assertEqual(prove.verdict(RECIPE, task, runs, WHERE), (None, "not tested yet with «Abre mis archivos.»", False))

    def test_what_is_measured_now_without_it_goes_before_what_was_known(self):
        runs = three(True) + three(False, requests=2, seconds=5.0)
        self.assertIn("no better", prove.verdict(dict(RECIPE, proof=[Settled.PROOF]), TASK, runs, WHERE)[1])

    def test_what_is_known_without_it_is_of_the_same_task(self):
        other = dict(TASK, start=["https://a.example/"])
        runs = [{**r, "mark": prove.mark(RECIPE, other)} for r in three(True)]
        shipped = dict(RECIPE, proof=[Settled.PROOF])
        self.assertEqual(prove.verdict(shipped, other, runs, WHERE), (None, "tested 0 times without it, and it takes 3", False))

    def test_with_other_settings_it_is_another_test(self):
        quiet = dict(WHERE, set={"effort": "none"})
        runs = three(True, set={"effort": "none"}) + three(False, set={"effort": "none"})
        self.assertIsNone(prove.verdict(RECIPE, TASK, runs, WHERE)[0])
        self.assertIsNotNone(prove.verdict(RECIPE, TASK, runs, quiet)[0])

    def test_only_the_runs_of_these_steps_in_this_place_count(self):
        others = [
            *three(True, recipe=dict(RECIPE, steps=["key mod+t"]), ok=False),
            *three(True, system="windows", ok=False),
            *three(True, model="another", ok=False),
            *three(True, tier="fast", ok=False),
            # The browser did not open: it says nothing about the recipe.
            run(True, ok=False, end="not run"),
        ]
        proof, _, _ = prove.verdict(RECIPE, TASK, others + three(True) + three(False), WHERE)
        self.assertEqual(proof["with"]["runs"], 3)

    def test_for_a_new_version_the_figures_without_it_can_be_the_ones_of_before(self):
        proof, _, _ = prove.verdict(RECIPE, TASK, three(True) + three(False), WHERE)
        shipped = dict(RECIPE, proof=[proof])
        again, _, _ = prove.verdict(shipped, TASK, three(True, app="0.3.0", date="2027-01-10"), WHERE)
        self.assertEqual((again["app"], again["without"]), ("0.3.0", proof["without"]))
        # With another model they say nothing.
        other = dict(WHERE, model="another")
        self.assertIsNone(prove.verdict(shipped, TASK, three(True, model="another"), other)[0])

    def test_with_the_same_requests_the_seconds_of_another_day_say_nothing(self):
        shipped = dict(RECIPE, proof=[Settled.PROOF])
        for seconds in (1.0, 20.0):
            proof, why, enough = prove.verdict(shipped, TASK, three(True, requests=4, seconds=seconds), WHERE)
            self.assertEqual((proof, enough), (None, False))
            self.assertIn("--arms with,without", why)
        # With the ones of the same day, they do.
        runs = three(True, requests=4, seconds=5.0) + three(False)
        self.assertIsNotNone(prove.verdict(shipped, TASK, runs, WHERE)[0])
        # And without looking at them if one without it fails, or if it takes more requests.
        fails = dict(RECIPE, proof=[{**Settled.PROOF, "without": {"runs": 3, "wins": 2, "requests": 4, "seconds": 9.0}}])
        self.assertIsNotNone(prove.verdict(fails, TASK, three(True, requests=4, seconds=20.0), WHERE)[0])
        self.assertIn("no better", prove.verdict(shipped, TASK, three(True, requests=5, seconds=1.0), WHERE)[1])

    def test_the_first_time_on_another_system_they_are_the_ones_of_where_it_was_proven(self):
        there = dict(WHERE, system="windows")
        shipped = dict(RECIPE, proof=[prove.verdict(RECIPE, TASK, three(True) + three(False), WHERE)[0]])
        proof, _, _ = prove.verdict(shipped, TASK, three(True, system="windows"), there)
        self.assertEqual((proof["system"], proof["with"]["runs"]), ("windows", 3))
        self.assertEqual(proof["without"], {**shipped["proof"][0]["without"], "system": "linux"})
        # The seconds of another computer do not say that it is quicker, neither now nor in the next version.
        same = three(True, system="windows", requests=4, seconds=1.0)
        for proofs in (shipped["proof"], [*shipped["proof"], proof]):
            self.assertIn("--arms with,without", prove.verdict(dict(RECIPE, proof=proofs), TASK, same, there)[1])
        # Nor its requests that it is worse: without it, there it may take more too.
        more = three(True, system="windows", requests=6)
        for proofs in (shipped["proof"], [*shipped["proof"], proof]):
            verdict = prove.verdict(dict(RECIPE, proof=proofs), TASK, more, there)
            self.assertEqual((verdict[0], verdict[2]), (None, False))
            self.assertIn("--arms with,without", verdict[1])
        # Once it is known there, it is.
        proof, why, enough = prove.verdict(shipped, TASK, more + three(False, system="windows"), there)
        self.assertEqual((proof, enough), (None, True))

    def test_what_was_measured_without_it_stands_when_its_steps_change(self):
        fixed = dict(RECIPE, steps=["key mod+t", "type {place}\\n"])
        proof, _, _ = prove.verdict(fixed, TASK, three(True, recipe=fixed) + three(False), WHERE)
        self.assertEqual(proof["without"]["runs"], 3)

    def test_the_mark_changes_with_what_is_tested_and_not_with_the_rest(self):
        mark = prove.mark(RECIPE, TASK)
        # The words that find it are not given to the model, and each run says whether they did.
        self.assertEqual(mark, prove.mark(dict(RECIPE, id="f1", why="", sources=[], proof=[], said={}, **{"not": ["x"]}), TASK))
        self.assertNotEqual(mark, prove.mark(dict(RECIPE, avoid=["key f5"]), TASK))
        self.assertNotEqual(mark, prove.mark(RECIPE, dict(TASK, check=[{"url": "other"}])))

    def test_the_mark_changes_with_the_replica(self):
        task = dict(TASK, replicas={"a.example": "whatsapp.html"})
        before = prove.mark(None, task)
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(prove, "REPLICAS", pathlib.Path(folder)):
            (prove.REPLICAS / "whatsapp.html").write_text("another", encoding="utf-8")
            self.assertNotEqual(before, prove.mark(None, task))


class Settled(unittest.TestCase):
    PROOF = prove.verdict(RECIPE, TASK, three(True) + three(False), WHERE)[0]

    def setUp(self):
        self.catalog = {"next": 7, "recipes": []}
        self.pending = {"recipes": [copy.deepcopy(RECIPE)]}

    def test_a_proven_one_gets_a_number_that_nobody_had(self):
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        self.assertEqual(self.pending["recipes"], [])
        self.assertEqual(self.catalog["next"], 8)
        shipped = self.catalog["recipes"][0]
        self.assertEqual((shipped["id"], shipped["proof"]), ("f7", [self.PROOF]))
        self.assertNotIn("why", shipped)

    def test_one_that_is_not_waits_with_the_reason(self):
        prove.settle(self.catalog, self.pending, "open-files", "linux", None, "it works 2 of 3 times")
        self.assertEqual(self.catalog, {"next": 7, "recipes": []})
        self.assertEqual(self.pending["recipes"][0]["why"], "it works 2 of 3 times")

    def test_the_proof_of_another_system_is_added_and_the_one_of_the_same_replaced(self):
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        for system, app in (("windows", "0.2.1"), ("linux", "0.3.0")):
            prove.settle(self.catalog, self.pending, "open-files", system, dict(self.PROOF, system=system, app=app), "")
        proofs = {p["system"]: p["app"] for p in self.catalog["recipes"][0]["proof"]}
        self.assertEqual(proofs, {"linux": "0.3.0", "windows": "0.2.1"})

    def test_where_it_fails_it_is_not_given_any_more(self):
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        prove.settle(self.catalog, self.pending, "open-files", "windows", None, "it works 1 of 3 times")
        shipped = self.catalog["recipes"][0]
        self.assertEqual(shipped["systems"], ["mac", "linux"])
        self.assertEqual(shipped["not_on"], {"windows": "it works 1 of 3 times"})
        # And there it can come back.
        prove.settle(self.catalog, self.pending, "open-files", "windows", dict(self.PROOF, system="windows"), "")
        self.assertEqual({"systems", "not_on"} & set(self.catalog["recipes"][0]), set(), "it is for all of them")

    def test_what_happened_on_a_system_is_known_while_it_waits(self):
        # It fails where it was proven, and works in another one: it is not given where it fails.
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        prove.settle(self.catalog, self.pending, "open-files", "linux", None, "it works 1 of 3 times")
        self.assertEqual(self.pending["recipes"][0]["not_on"], {"linux": "it works 1 of 3 times"})
        prove.settle(self.catalog, self.pending, "open-files", "windows", dict(self.PROOF, system="windows"), "")
        shipped = self.catalog["recipes"][0]
        self.assertEqual((shipped["systems"], shipped["not_on"]), (["windows", "mac"], {"linux": "it works 1 of 3 times"}))
        self.assertNotIn("why", shipped)

    def test_one_that_is_only_for_some_systems_is_not_given_on_others(self):
        self.pending["recipes"][0]["systems"] = ["windows", "linux"]
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        self.assertEqual(self.catalog["recipes"][0]["systems"], ["windows", "linux"])
        prove.settle(self.catalog, self.pending, "open-files", "windows", None, "it works 1 of 3 times")
        self.assertEqual(self.catalog["recipes"][0]["systems"], ["linux"])

    def test_without_a_proof_left_it_waits_again_and_keeps_its_number(self):
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        prove.settle(self.catalog, self.pending, "open-files", "linux", None, "it works 1 of 3 times")
        self.assertEqual(self.catalog, {"next": 8, "recipes": []})
        waiting = self.pending["recipes"][0]
        self.assertEqual((waiting["id"], waiting["why"]), ("f7", "it works 1 of 3 times"))
        self.assertNotIn("proof", waiting)
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        self.assertEqual((self.catalog["next"], self.catalog["recipes"][0]["id"]), (8, "f7"))
        self.assertNotIn("not_on", self.catalog["recipes"][0])


class Written(unittest.TestCase):
    HERE = {"system": prove.SYSTEM, "model": prove.MODEL}
    SHIPPED = {"id": "f1", **{k: v for k, v in RECIPE.items() if k != "why"}, "proof": [{**Settled.PROOF, **HERE}]}
    WAITING = dict(RECIPE, name="wait-files", steps=["key f5"], why="needs a Mac")

    def ended(self, runs, *more, app=b"this one", catalog=(SHIPPED,), pending=(WAITING,), tasks=("open-files", "wait-files"),
              write=True):
        """What `main` leaves in the catalog and in the ones that wait, and how it ends, when these runs are written down."""
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            files = {"CATALOG": {"next": 2, "recipes": [*catalog]}, "PENDING": {"recipes": [*pending]},
                     "TASKS": {name: TASK for name in tasks}}
            for name, value in files.items():
                (work / name).write_text(json.dumps(value), encoding="utf-8")
            (work / "app.exe").write_bytes(app)
            (work / "app.exe").chmod(0o755)
            # A note can have any character in it, and the last line can be cut.
            lines = [json.dumps({**r, "note": "one\u2028two"}, ensure_ascii=False) for r in runs]
            (work / "runs.jsonl").write_text("\n".join([*lines, '{"recipe": "open-f']), encoding="utf-8")
            called = ["prove.py", "--app", str(work / "app.exe"), "--browser", str(work / "app.exe"), "--runs", "0",
                      *["--write"][:write], "--work", folder, *more]
            places = {name: work / name for name in files}
            with (mock.patch.multiple(prove, **places), mock.patch.object(sys, "argv", called),
                  contextlib.redirect_stdout(io.StringIO()) as said, self.assertRaises(SystemExit) as end):
                prove.main()
            self.said = said.getvalue()
            return prove.load(work / "CATALOG")["recipes"], prove.load(work / "PENDING")["recipes"], end.exception.code

    def now(self, with_it, build=hashlib.sha256(b"this one").hexdigest()[:12], **more):
        return three(with_it, **{**self.HERE, "build": build, **more})

    def test_nothing_is_written_until_there_are_enough_runs(self):
        fails = {"why": mock.ANY, "not_on": {prove.SYSTEM: mock.ANY}, "systems": mock.ANY}
        gone = {k: v for k, v in {**self.SHIPPED, **fails}.items() if k != "proof"}
        for runs, catalog, pending in (
            (self.now(True)[:1], [self.SHIPPED], [self.WAITING]),
            (self.now(True, ok=False)[:1], [self.SHIPPED], [self.WAITING]),
            (self.now(True, ok=False), [], [self.WAITING, gone]),
        ):
            self.assertEqual(self.ended(runs)[:2], (catalog, pending))
            self.assertEqual(self.ended(runs, "--pending")[:2], ([self.SHIPPED], [self.WAITING]))

    def test_nothing_is_written_if_nobody_asks_for_it(self):
        runs = self.now(True, ok=False)
        self.assertEqual(self.ended(runs, write=False), ([self.SHIPPED], [self.WAITING], 1))
        self.assertIn("OUT    open-files", self.said)
        self.assertEqual(self.ended(runs)[0], [])

    def test_each_app_is_judged_by_its_own_runs(self):
        for before, now, end in ((False, True, 0), (True, False, 1)):
            runs = self.now(True, build="another", ok=before) + self.now(True, ok=now)
            catalog, _, code = self.ended(runs)
            self.assertEqual((len(catalog), code), (int(now), end))
        # The ones of the app of before do not say that this one works, however many they are and in whatever order.
        for runs in (self.now(True, build="another"), self.now(True)[:2] + self.now(True, build="another")):
            catalog, _, code = self.ended(runs)
            self.assertEqual((catalog, code), ([self.SHIPPED], 1))
            self.assertRegex(self.said, r"\? +open-files +tested")

    def jobs(self, *more, **files):
        """Which ones it would run, and which recipes the tool would have for it."""
        asked = []

        def play(args, recipes, tasks, jobs, record, bench):
            asked.append((sorted({name for name, _, _ in jobs}), [(r["name"], r["id"]) for r in recipes]))

        with mock.patch.object(prove, "play", play):
            self.ended([], "--runs", "1", *more, **files)
        return asked[0]

    def test_one_that_failed_is_tested_again_in_the_next_version(self):
        # It waits now, with the number that it had. The ones that never went out wait for somebody to ask for them.
        failed = {**self.WAITING, "name": "wait-files", "id": "f5"}
        never = {**self.WAITING, "name": "never-files", "when": "never"}
        both = {"pending": [never, failed], "tasks": ["open-files", "wait-files", "never-files"]}
        self.assertEqual(self.jobs(**both), (["open-files", "wait-files"], [("open-files", "f1"), ("wait-files", "f5")]))
        self.assertEqual(self.jobs("--only", "wait-files", **both)[0], ["wait-files"])
        # What does not go out does not stop anybody from making a version.
        self.assertEqual(self.ended(self.now(True), **both)[2], 0)
        self.assertRegex(self.said, r"\? +wait-files +tested 0")

    def test_the_ones_that_wait_are_run_with_a_number_of_their_own(self):
        never = {**self.WAITING, "name": "never-files", "when": "never"}
        names, numbers = self.jobs("--pending", pending=[self.WAITING, never], tasks=["open-files", "wait-files", "never-files"])
        self.assertEqual(names, ["never-files", "wait-files"])
        self.assertEqual(len({number for _, number in numbers}), 3)

    def test_what_somebody_else_wrote_meanwhile_stays(self):
        proof = dict(Settled.PROOF, system=prove.SYSTEM)
        one, two, three = (dict(RECIPE, name=name, when=name) for name in ("one", "two", "three"))
        with tempfile.TemporaryDirectory() as folder:
            catalog, pending = pathlib.Path(folder) / "catalog", pathlib.Path(folder) / "pending"
            with mock.patch.multiple(prove, CATALOG=catalog, PENDING=pending), contextlib.redirect_stdout(io.StringIO()) as said:
                # Since this one began, another proved the second one, and the steps of the third one are others.
                prove.save(catalog, {"next": 8, "recipes": [dict(two, id="f7", proof=[proof])]})
                prove.save(pending, {"recipes": [one, dict(three, steps=["key f5"])]})
                prove.write([(one, proof, ""), (three, proof, "")], {name: TASK for name in ("one", "three")})
            self.assertEqual([(r["name"], r["id"]) for r in prove.load(catalog)["recipes"]], [("two", "f7"), ("one", "f8")])
            self.assertEqual([(r["name"], r["steps"]) for r in prove.load(pending)["recipes"]], [("three", ["key f5"])])
        self.assertIn("three", said.getvalue())

    def test_it_reads_the_same_and_no_line_is_long_if_it_can_be_split(self):
        value = {"next": 2, "recipes": [dict(RECIPE, steps=["a" * 90, "b" * 90, "«ñ»"]), {}, []], "none": None}
        text = prove.written(value)
        self.assertEqual(json.loads(text), value)
        self.assertLessEqual(max(len(line) for line in text.splitlines()), 120)
        self.assertIn('"es": ["abre mis archivos"]', text)
        self.assertIn("«ñ»", text)


class FakeBrowser:
    downloads = pathlib.Path("/nonexistent")

    def __init__(self, urls, says=None):
        self.urls = lambda: urls
        self.evaluate = lambda script, site=None: says


class Checks(unittest.TestCase):
    def test_every_part_of_a_check_has_to_hold(self):
        page = FakeBrowser(["https://a.example/one"], True)
        self.assertTrue(prove.holds({"url": "/one$", "js": "x", "answer": "(?i)done"}, page, "Done."))
        self.assertFalse(prove.holds({"url": "/two$"}, page, "Done."))
        self.assertFalse(prove.holds({"url": "/one$", "answer": "42"}, page, "Done."))
        self.assertFalse(prove.holds({"js": "x"}, FakeBrowser([], "yes"), ""))
        self.assertFalse(prove.holds({"file": "*.pdf"}, page, ""))

    def test_a_check_can_ask_the_system(self):
        ask = [sys.executable, "-c", "print('AppsUseLightTheme 0x0')"]
        self.assertTrue(prove.holds({"run": ask, "gives": "0x0$"}, FakeBrowser([]), ""))
        self.assertFalse(prove.holds({"run": ask, "gives": "0x1$"}, FakeBrowser([]), ""))

    def test_words_of_the_phrase_go_into_the_check(self):
        self.assertEqual(prove.fill({"js": "a('{to}')", "n": 3}, {"to": "Ana"}), {"js": "a('Ana')", "n": 3})

    def test_what_a_browser_keeps_is_read_when_it_is_closed(self):
        with tempfile.TemporaryDirectory() as folder:
            home = pathlib.Path(folder) / "Default"
            home.mkdir()
            (home / "Preferences").write_text('{"browser": {"theme": {"color_scheme": 2}}}', encoding="utf-8")
            with sqlite3.connect(home / "History") as history:
                history.execute("create table urls (url text)")
                history.execute("insert into urls values ('https://a.example/one')")
            history.close()
            self.assertEqual(browser.preference(folder, "browser.theme.color_scheme"), 2)
            self.assertIsNone(browser.preference(folder, "browser.none.at_all"))
            self.assertTrue(prove.holds_after({"preference": "browser.theme.color_scheme", "is": 2}, folder))
            self.assertFalse(prove.holds_after({"preference": "browser.theme.color_scheme", "is": 1}, folder))
            self.assertFalse(prove.holds_after({"not_visited": "a.example"}, folder))
            self.assertTrue(prove.holds_after({"not_visited": "b.example"}, folder))


class TheBrowser(unittest.TestCase):
    def test_a_check_is_so_if_it_is_so_in_any_of_the_tabs(self):
        says = {"empty": None, "old": False, "new": True}
        three = browser.Browser.__new__(browser.Browser)
        three.pages = {name: name for name in says}
        three.tabs = lambda: [{"targetId": name, "url": f"https://{name}.example"} for name in says]
        three.call = lambda method, params, page: {"result": {"value": says[page]}}
        self.assertIs(three.evaluate("done"), True)
        self.assertIs(three.evaluate("done", "old"), False)
        self.assertIsNone(three.evaluate("done", "empty"))

    def opened(self, focus=True, state="complete", wrong=None):
        """What it asks the browser for to open two pages, when they say that about the keyboard and about themselves."""
        asked = []
        one = browser.Browser.__new__(browser.Browser)
        one.pages = {"first": "page of first", "second": "page of second"}
        # A site can send to another address.
        one.tabs = lambda: [{"targetId": tab, "url": "https://sent.example/"} for tab in ("blank", "first", "second")]

        def call(method, params, page=None):
            if method == "Runtime.evaluate":
                return {"result": {"value": focus if "hasFocus" in params["expression"] else state}}
            asked.append((method, params.get("url") or params["targetId"], page))
            return {"targetId": "first" if len(asked) == 1 else "second", "errorText": wrong}

        one.call = call
        one.open(["about:blank"])
        self.assertEqual(asked, [])
        one.open(["https://a.example/", "https://b.example/?c#d"])
        return asked

    def test_the_pages_of_the_beginning_go_in_new_tabs_where_the_keyboard_is_in_the_page(self):
        # Not with its address from the start: the page would be asked for before the local copies are in place. And not from
        # a blank one, where the keyboard is in the address bar and can stay there.
        self.assertEqual(self.opened(), [
            ("Target.createTarget", "data:,", None), ("Page.navigate", "https://a.example/", "page of first"),
            ("Target.createTarget", "data:,", None), ("Page.navigate", "https://b.example/?c#d", "page of second"),
            ("Target.closeTarget", "blank", None),
        ])

    def test_nothing_is_measured_while_the_keyboard_is_out_of_the_page(self):
        with mock.patch.object(browser, "TO_FOCUS", 0.1), self.assertRaisesRegex(TimeoutError, "in front"):
            self.opened(focus=False)

    def test_nothing_is_measured_on_a_page_that_did_not_load(self):
        with self.assertRaisesRegex(ConnectionError, "https://a.example/: net::ERR_FAILED"):
            self.opened(wrong="net::ERR_FAILED")
        with mock.patch.object(browser, "TO_LOAD", 0.1):
            for state in (None, "loading", "error 503"):
                with self.assertRaisesRegex(TimeoutError, "https://a.example/ did not load"):
                    self.opened(state=state)
            self.opened(state="interactive")

    def test_one_that_closed_does_not_make_anybody_wait(self):
        one = browser.Browser.__new__(browser.Browser)
        one.answers, one.gone, one.next, one.lock = {}, False, 0, threading.Lock()
        one.wire = mock.Mock(receive=mock.Mock(side_effect=ConnectionError))
        one._listen()
        with self.assertRaisesRegex(ConnectionError, "the browser closed"):
            one.call("Target.getTargets")

    def test_it_shares_nothing_with_the_one_of_whoever_is_there(self):
        opened, real = [], subprocess.Popen

        def program(line, **more):
            opened.append((line, more, real([sys.executable, "-c", "import time; time.sleep(60)"], **more)))
            return opened[-1][2]

        with (tempfile.TemporaryDirectory() as folder, mock.patch.object(browser.subprocess, "Popen", program),
              mock.patch.object(browser, "TO_OPEN", 0.1), self.assertRaises(OSError)):
            browser.Browser("a browser", pathlib.Path(folder) / "profile", free_port(), [], flags=["--more"])
        line, more, process = opened[0]
        for flag in (f"--user-data-dir={pathlib.Path(folder) / 'profile'}", "--mute-audio", "--no-first-run", "--more"):
            self.assertIn(flag, line)
        # Ctrl+C is for this program, that closes the others when what had begun ends.
        self.assertTrue(browser.APART.items() <= more.items() and browser.APART)
        # And one that could not be opened is not left open.
        self.assertIsNotNone(process.poll())

    @unittest.skipIf(sys.platform == "win32", "the browser of this test is a script")
    def test_why_it_did_not_open_is_said(self):
        with tempfile.TemporaryDirectory() as folder:
            program = pathlib.Path(folder) / "chrome"
            program.write_text("#!/bin/sh\necho No usable sandbox >&2\nexit 1\n", encoding="utf-8")
            program.chmod(0o755)
            with self.assertRaisesRegex(ConnectionError, "the browser did not open: No usable sandbox"):
                browser.Browser(str(program), pathlib.Path(folder) / "lane/profile", free_port(), [])

    def test_a_site_with_a_local_copy_is_never_asked_for(self):
        with tempfile.TemporaryDirectory() as folder:
            copied = pathlib.Path(folder) / "mail.html"
            copied.write_text("the copy", encoding="utf-8")
            one, sent = browser.Browser.__new__(browser.Browser), []
            one.replicas, one.pages, one._send = {"mail.example": copied}, {}, lambda *asked: sent.append(asked)
            one._event({"method": "Target.attachedToTarget", "params": {"sessionId": "s", "targetInfo": {"type": "page", "targetId": "t"}}})
            self.assertEqual(sent[0], ("Fetch.enable", {"patterns": [{"urlPattern": "*://mail.example/*"}]}, "s"))
            for kind, address, code, body in (("Document", "https://mail.example/u/0?a#b", 200, b"the copy"),
                                              ("Image", "https://mail.example/logo.png", 404, b"")):
                one._event({"method": "Fetch.requestPaused", "sessionId": "s",
                            "params": {"requestId": "r", "resourceType": kind, "request": {"url": address}}})
                method, answer, page = sent[-1]
                self.assertEqual((method, answer["responseCode"], base64.b64decode(answer["body"]), page),
                                 ("Fetch.fulfillRequest", code, body, "s"))

    def test_the_one_that_was_left_open_is_not_taken_for_the_new_one(self):
        with socket.create_server(("127.0.0.1", 0)) as other, tempfile.TemporaryDirectory() as folder:
            with mock.patch.object(browser.subprocess, "Popen") as program, self.assertRaisesRegex(ConnectionError, "port"):
                browser.Browser("a browser", pathlib.Path(folder) / "profile", other.getsockname()[1], [])
            program.assert_not_called()


class OnSomebodysComputer(unittest.TestCase):
    """There, the tests share the screen, the keyboard and the programs of whoever has it."""

    def test_only_what_the_test_opens_is_shown_or_touched(self):
        installed = ["Microsoft Edge", "Gmail", "OUTLOOK", "msedge", "explorer"]
        guard = prove.guard("windows", "C:\\Program Files\\Edge\\msedge.exe", "C:\\lab\\profile", installed)
        self.assertEqual(guard["only_new_windows"], "yes")
        self.assertEqual(guard["allowed_apps"], "msedge")
        self.assertEqual(guard["browser_profile"], "C:\\lab\\profile")
        # No program can be opened, not even the browser as the menu opens it: it has the accounts of whoever is there. The
        # one of the test is called as its executable.
        self.assertEqual(guard["blocked_apps"], "explorer, gmail, microsoft edge, outlook")
        # Nor what shows the windows, the folders or the printers that somebody has.
        for system, keys in (("windows", ("win", "ctrl+esc", "alt+tab", "alt+esc", "ctrl+o", "ctrl+s", "ctrl+p")),
                             ("mac", ("cmd+space", "cmd+tab", "cmd+h", "ctrl+up", "cmd+o", "cmd+s", "cmd+p"))):
            blocked = prove.OTHER_WINDOWS[system].split(", ")
            self.assertEqual([k for k in keys if k not in blocked], [])
        self.assertEqual(guard["blocked_keys"], prove.OTHER_WINDOWS["windows"])

    def test_on_a_mac_a_program_has_a_name_and_an_identifier(self):
        with tempfile.TemporaryDirectory() as folder:
            for name in ("Notes", "Chrome, the one", "Broken"):
                contents = pathlib.Path(folder) / f"{name}.app" / "Contents"
                (contents / "MacOS").mkdir(parents=True)
                if name != "Broken":
                    (contents / "Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": f"org.example.{name[0]}"}))
            browser = contents.parent.parent / "Chrome, the one.app/Contents/MacOS/Chrome"
            with (mock.patch.object(prove, "MAC_FOLDERS", [folder, "/nonexistent"]), contextlib.redirect_stdout(io.StringIO()) as said,
                  mock.patch.object(prove, "command", return_value=f"/sbin/launchd\n{browser}\n/x/Mail.app/Contents/MacOS/Mail")):
                found = prove.installed("mac")
                self.assertEqual(found, ["Broken", "Mail", "Notes", "org.example.C", "org.example.N"])
                guard = prove.guard("mac", str(browser), "/lab/profile", found)
            # A comma would make two of it in the settings.
            self.assertIn("Chrome, the one", said.getvalue())
        self.assertEqual((guard["allowed_apps"], guard["blocked_apps"]), ("org.example.C", "broken, mail, notes, org.example.n"))
        self.assertIn("Control Center", guard["ignored_overlays"])

    def test_on_windows_they_are_the_ones_of_the_menu_and_the_ones_that_are_open(self):
        with mock.patch.object(prove, "command", return_value="Gmail\nC# docs\n\nexplorer\nGmail") as asked:
            with contextlib.redirect_stdout(io.StringIO()) as said:
                self.assertEqual(prove.installed("windows"), ["Gmail", "explorer"])
        self.assertIn("C# docs", said.getvalue())
        for asks in ("Get-StartApps", "Get-Process"):
            self.assertIn(asks, " ".join(asked.call_args.args[0]))
        # With nothing to block, anything could be opened.
        with mock.patch.object(prove, "command", return_value=""), self.assertRaisesRegex(prove.NotRun, "programs"):
            prove.installed("windows")


class OnItsOwnScreen(unittest.TestCase):
    def test_it_is_not_the_one_of_whoever_is_there(self):
        theirs = {"DISPLAY": ":0", "WAYLAND_DISPLAY": "wayland-0", "SWAYSOCK": "/run/sway", "HYPRLAND_INSTANCE_SIGNATURE": "one",
                  "DBUS_SESSION_BUS_ADDRESS": "unix:path=/run/bus", "XDG_RUNTIME_DIR": "/run/user/1000", "PULSE_SERVER": "/run/pulse"}
        given = []
        with (tempfile.TemporaryDirectory() as folder, mock.patch.dict(os.environ, theirs),
              mock.patch.object(prove.subprocess, "Popen", lambda line, **more: given.append(more["env"]) or mock.Mock()),
              mock.patch.object(prove, "once_open", return_value={"WAYLAND_DISPLAY": "its own"})):
            desk = prove.Desk(pathlib.Path(folder), (1, 1))
            given += [desk.env, desk.programs(pathlib.Path(folder), "b", "p")]
            desk.close()
        self.assertEqual(len(given), 3)
        for env in given:
            self.assertEqual([name for name, value in theirs.items() if env.get(name) == value], [])

    def test_the_browser_of_the_menu_is_the_one_of_the_test_wherever_it_is(self):
        words = ["/opt/a b/chrome", "--user-data-dir=/tmp/it's 100% $HOME \"new\"/profile"]
        with tempfile.TemporaryDirectory() as folder:
            desk = prove.Desk.__new__(prove.Desk)
            desk.env, desk.flags = {}, []
            desk.programs(pathlib.Path(folder), words[0], words[1].split("=", 1)[1])
            entry = (pathlib.Path(folder) / "data/applications/google-chrome.desktop").read_text(encoding="utf-8")
        line = next(line for line in entry.splitlines() if line.startswith("Exec="))
        self.assertTrue(line.endswith(" %U"))
        self.assertEqual([word.replace("%%", "%") for word in shlex.split(line[5:-3])], words)


class ATask(unittest.TestCase):
    def test_what_changes_in_each_sentence_is_put_wherever_it_is_named(self):
        task = {"say": [{"in": "es-ES", "text": "Uno", "n": 1}, {"in": "en-US", "text": "Two", "n": 2}],
                "before": [["set", "{n}"]], "check": [{"js": "x === {n}"}]}
        said, asked = prove.asked(task, 3)
        self.assertEqual(said["text"], "Two")
        self.assertEqual(asked, {"before": [["set", "2"]], "check": [{"js": "x === 2"}], "after": []})

    def test_its_dates_are_always_in_the_month_after_this_one(self):
        task = {"say": [{"in": "es-ES", "text": "Del 9 al 12 de {month} de {year}", "leave": "9 {mon}"},
                        {"in": "fr-FR", "text": "Du 5 au 7 {month} {year}", "leave": "5 {mon}"},
                        {"in": "en-US", "text": "{month} 12, {year}", "leave": "{mon} 12"}],
                "check": [{"js": "/{leave}/"}]}
        for turn, today, text, looked_for in (
            (0, datetime.date(2026, 12, 23), "Del 9 al 12 de enero de 2027", "/9 ene/"),
            (1, datetime.date(2027, 1, 31), "Du 5 au 7 février 2027", "/5 fév/"),
            (2, datetime.date(2028, 2, 1), "March 12, 2028", "/Mar 12/"),
            # The first three letters are not enough for these two.
            (1, datetime.date(2027, 5, 31), "Du 5 au 7 juin 2027", "/5 juin/"),
            (1, datetime.date(2027, 6, 30), "Du 5 au 7 juillet 2027", "/5 juil/"),
        ):
            with mock.patch.object(prove.datetime, "date", mock.Mock(today=lambda day=today: day)):
                said, its = prove.asked(task, turn)
            self.assertEqual((said["text"], its["check"]), (text, [{"js": looked_for}]))
        # What was tested is the same whatever the month.
        self.assertIn("{month}", task["say"][0]["text"])

    def test_it_can_be_another_one_on_a_system(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(prove, "TASKS", pathlib.Path(folder) / "tasks"):
            prove.save(prove.TASKS, {"open-files": {**TASK, "warm": 1, "on": {"windows": {"warm": 4, "start": ["https://a.example"]}}}})
            self.assertEqual(prove.tasks_of("linux"), {"open-files": {**TASK, "warm": 1}})
            self.assertEqual(prove.tasks_of("windows"), {"open-files": {**TASK, "warm": 4, "start": ["https://a.example"]}})


#: In the place of the app: what it is asked says what it has to answer, and what to leave in its files.
APP = """#!{python}
import http.server, json, os, pathlib, sys, threading, urllib.request
home = pathlib.Path(os.environ["XDG_DATA_HOME"]) / "skydive-for-all"
settings = dict(line.split(" = ", 1) for line in (home / "skydive-for-all.conf").read_text().splitlines())
recipes = json.loads(pathlib.Path(os.environ["SKYDIVE_CATALOG"]).read_text())["recipes"]
given = [dict(r, id="f%08x" % n, origin="factory") for n, r in enumerate(recipes)
         if settings["catalog"] == "yes" and "SYSTEM" in r.get("systems", ["SYSTEM"])]
(home / "logs").mkdir()
stopped = threading.Event()

def note(file, *lines):
    with open(home / file, "a") as f:
        f.writelines(json.dumps(line) + chr(10) for line in lines)

class Door(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def say(self, value):
        body = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.say({{"ok": True, "memory": {{"recipes": given}}}})

    def do_POST(self):
        if self.path == "/quit":
            self.say({{"ok": True}})
            os._exit(0)
        if self.path == "/stop":
            note("stopped.jsonl", {{"it": "was"}})
            stopped.set()
            return self.say({{"ok": True}})
        asked = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/memory":
            note("memory.jsonl", asked)
            return self.say({{"ok": True}})
        # As the app does, for a few days.
        note("conversation.json", asked)
        if settings.get("model") == "simulated":
            told = {{"result": json.loads(os.environ["SEEN"])}}
        else:
            told = json.loads(asked["text"])
        # What it does with a phone, which is another program.
        for address, order in told.get("calls", []):
            urllib.request.urlopen(urllib.request.Request(address, json.dumps(order).encode())).close()
        if stopped.wait(told.get("lasts", 0)):
            told["result"] = {{"end": "stopped", "reason": "cancelledByUser"}}
        found = [r["id"] for r in given if r["name"] == told.get("finds")]
        model = settings.get("model", "gpt-6.1-terra")
        note("logs/app.jsonl", {{"event": "session_started", "model": model, "version": "0.2.1"}},
             {{"event": "task_started", "t_ms": 1000}}, {{"event": "recipes_searched", "found": found}},
             {{"event": "request_sent"}}, *told.get("log", []), {{"event": "task_ended", "t_ms": 42913.6, **told.get("ended", {{}})}})
        if told.get("closes"):
            os._exit(1)
        self.say(told.get("instead") or {{"ok": True, "result": told["result"]}})

# What is asked before anything else, to be quick after.
note("spend.jsonl", {{"usd": 0.01}})
note("started.jsonl", {{"with": sys.argv[1:]}})
door = http.server.ThreadingHTTPServer(("127.0.0.1", int(settings["port"])), Door)
(home / "token").write_text("t")
door.serve_forever()
"""


class Page:
    """In the place of the browser."""

    urls_are, opens, open_now, most_open = ["https://a.example/files"], True, 0, 0
    version = "Chrome/1.2.3"
    #: What it says each time that it is asked whether a site takes it for a robot. The last one, from then on.
    robot = [None]

    def __init__(self, program, profile, *_):
        self.downloads = pathlib.Path(profile)
        if not Page.opens:
            raise TimeoutError("the page did not load")
        Page.open_now += 1
        Page.most_open = max(Page.most_open, Page.open_now)

    def evaluate(self, script):
        if script == browser.ROBOT:
            said, *later = Page.robot
            Page.robot = later or [said]
            return said
        return "1920x1080" if script == prove.SIZE else None

    def urls(self):
        if Page.urls_are is None:
            raise ConnectionError("the browser closed")
        return Page.urls_are

    def close(self):
        Page.open_now -= 1


def free_port():
    """One with nobody on it or on the next ones."""
    while True:
        with contextlib.suppress(OSError), socket.create_server(("127.0.0.1", 0)) as door:
            port = door.getsockname()[1]
            for near in range(port + 1, port + 4):
                socket.create_server(("127.0.0.1", near)).close()
            return port


@unittest.skipIf(sys.platform == "win32", "the app of these tests is a script")
class ARun(unittest.TestCase):
    WENT_WELL = {"result": {"end": "finished", "note": "Done."}, "finds": "open-files"}

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = pathlib.Path(folder.name)
        self.app = self.work / "app"
        self.app.write_text(APP.replace("SYSTEM", prove.SYSTEM).format(python=sys.executable), encoding="utf-8")
        self.app.chmod(0o755)
        self.said = io.StringIO()
        for patch in (mock.patch.object(prove, "Desk", lambda *_: prove.Here()), mock.patch.object(prove, "Browser", Page),
                      mock.patch.object(prove, "TO_SETTLE", 0.1), mock.patch.multiple(Page, urls_are=Page.urls_are, opens=True,
                      open_now=0, most_open=0, robot=[None]), contextlib.redirect_stdout(self.said)):
            patch.__enter__()
            self.addCleanup(patch.__exit__, None, None, None)

    def bench(self, *told, lanes=1, budget=1.0, task=None, **more):
        say = [{"in": "en-US", "text": json.dumps(t)} for t in told or [self.WENT_WELL]]
        tasks = {"open-files": {"say": say, "check": [{"url": "files"}], "warm": 0, **(task or {})}}
        called = ["prove.py", "--app", str(self.app), "--browser", "b", "--work", str(self.work), "--lanes", str(lanes),
                  "--budget", str(budget), "--port", str(free_port())]
        with mock.patch.object(sys, "argv", called + [f"--{k}={v}" for k, v in more.items()]):
            args = prove.options()
        with mock.patch.dict(os.environ, {"OPENAI_API_KEY": "none"}):
            return prove.Bench(args, [dict(RECIPE, id="f1"), dict(RECIPE, id="f2", name="other", when="another")], tasks,
                               self.work / "runs.jsonl")

    def written(self):
        return prove.lines_of(self.work / "runs.jsonl")

    def test_what_happened_is_written_down(self):
        bench = self.bench()
        run = bench.run("open-files", True, 0)
        self.assertEqual(self.written(), [run])
        kept = {k: run[k] for k in ("ok", "end", "given", "requests", "seconds", "usd", "model", "app", "system")}
        self.assertEqual(kept, {"ok": True, "end": "finished", "given": ["open-files"], "requests": 1, "seconds": 41.91,
                                "usd": 0.005, "model": prove.MODEL, "app": "0.2.1", "system": prove.SYSTEM})
        self.assertEqual((bench.spent, bench.stop), (0.005, None))
        self.assertTrue(run["build"])
        self.assertEqual((run["browser"], run["screen"]), ("Chrome/1.2.3", "1920x1080"))
        # Without the recipe, none is given.
        self.assertEqual(bench.run("open-files", False, 0)["given"], [])

    def test_the_app_does_not_learn_from_it(self):
        # It would begin a few seconds after a task that went wrong, with a request of its own that nobody counts.
        for told in ({"result": {"end": "failed"}}, self.REFUSED):
            self.bench(told).run("open-files", True, 0)
            self.assertEqual(prove.lines_of(self.work / "runs/open-files-with-0/memory.jsonl"), [{"enabled": False}])

    def test_one_that_did_not_end_in_time_is_not_done(self):
        late = {"instead": {"ok": False, "error": "timeout", "message": "It has not finished yet."}}
        run = self.bench(late).run("open-files", True, 0)
        self.assertEqual((run["check"], run["ok"], run["end"], run["note"]), (True, False, "timeout", "It has not finished yet."))

    def test_what_the_browser_writes_when_it_closes_is_looked_at_then(self):
        for scheme, good in ((2, True), (1, False)):
            with mock.patch.object(prove, "preference", lambda profile, name, said=scheme: said if Page.open_now == 0 else None):
                task = {"check": [{"url": "files"}, {"preference": "browser.theme.color_scheme", "is": 2}]}
                self.assertIs(self.bench(task=task).run("open-files", True, 0)["ok"], good)

    def test_the_key_is_only_in_the_environment_of_the_app(self):
        lines, real = [], subprocess.Popen

        def program(line, **more):
            lines.append((line, more["env"].get("OPENAI_API_KEY")))
            return real(line, **more)

        bench = self.bench()
        bench.key = "sk-secret"
        with mock.patch.object(prove.subprocess, "Popen", program):
            self.assertTrue(bench.run("open-files", True, 0)["ok"])
        self.assertEqual([key for _, key in lines], ["sk-secret"])
        self.assertNotIn("sk-secret", str([line for line, _ in lines]) + self.said.getvalue())
        for file in self.work.rglob("*"):
            self.assertFalse(file.is_file() and b"sk-secret" in file.read_bytes(), file)

    def test_what_is_not_the_fault_of_the_recipe_does_not_count(self):
        for reason in ("modelFailed", "budgetSpent", "foreignScreen", "sessionLocked", "cancelledByUser", "takeoverEscape"):
            with self.subTest(reason):
                bench = self.bench({"result": {"end": "failed", "reason": reason, "note": "explorer (Shell_TrayWnd)"}})
                run = bench.run("open-files", True, 0)
                self.assertEqual((run["ok"], run["end"]), (False, "not run"))
                self.assertIn(reason, run["note"])
                self.assertIn("Shell_TrayWnd", run["note"])
                # It is paid all the same, and it is tried twice unless somebody stopped it.
                self.assertAlmostEqual(bench.spent, 0.005 if bench.stop else 0.01)
        for reason in ("maxTurns", "noProgress", "timeout", None):
            run = self.bench({"result": {"end": "failed", "reason": reason}}).run("open-files", True, 0)
            self.assertEqual((run["ok"], run["end"]), (False, "failed"))

    def test_what_this_computer_has_is_added_to_what_the_tool_keeps_away(self):
        guard = {"blocked_keys": "win, alt+tab", "blocked_apps": "mail", "allowed_apps": "b"}
        with mock.patch.object(prove, "SYSTEM", "windows"), mock.patch.object(prove, "guard", lambda *_: guard):
            bench = self.bench()
            bench.installed = ["Mail"]
            bench.args.set = {"blocked_keys": "alt+1, alt+2", "ignored_overlays": "Cursor", "effort": "none"}
            settings = bench._settings(1, True, {"in": "es-ES"}, "profile", None)
        self.assertEqual((settings["blocked_keys"], settings["blocked_apps"]), ("win, alt+tab, alt+1, alt+2", "mail"))
        self.assertEqual((settings["ignored_overlays"], settings["effort"]), ("Cursor", "none"))

    def test_somebody_who_stops_it_stops_it_all(self):
        bench = self.bench({"result": {"end": "stopped", "reason": "cancelledByUser"}})
        bench.run("open-files", True, 0)
        self.assertIn("stopped it", bench.stop)
        self.assertIsNone(bench.run("open-files", True, 1))

    def test_the_first_429_stops_it(self):
        for code in ("rate_limited", "quota_exceeded", "unauthorized"):
            with self.subTest(code):
                # Also if the app asked again and it went well.
                bench = self.bench({**self.WENT_WELL, "log": [{"event": "request_failed", "failure": code}]})
                self.assertEqual(bench.run("open-files", True, 0)["end"], "not run")
                self.assertIn("OpenAI", bench.stop)
        # Neither a figure nor another failure says that.
        bench = self.bench({**self.WENT_WELL, "log": [{"event": "request_failed", "failure": "network", "t_ms": 1429.4}]})
        self.assertEqual((bench.run("open-files", True, 0)["ok"], bench.stop), (True, None))

    REFUSED = {"result": {"end": "failed", "reason": "modelFailed"}, "log": [{"event": "request_failed", "failure": "rate_limited"}]}

    def test_after_the_first_429_nobody_asks_for_anything_else(self):
        """The credit is of whoever has the key, and what is measured after one says nothing."""
        # The second one is refused while the first one is in the middle of its task, and the third one waits for its turn.
        bench = self.bench({**self.WENT_WELL, "lasts": 60}, self.REFUSED, self.WENT_WELL, lanes=2)
        lanes = [threading.Thread(target=bench.run, args=("open-files", True, turn)) for turn in range(3)]
        began = time.monotonic()
        for lane, ready in zip(lanes, (lambda: bench.busy, bench.lanes.empty, lambda: True)):
            lane.start()
            while not ready() and time.monotonic() - began < 30:
                time.sleep(0.01)
        for lane in lanes:
            lane.join()
        self.assertLess(time.monotonic() - began, 30)
        no = "OpenAI answered rate_limited."
        # And nobody stopped the first one: it does not say so.
        self.assertEqual(sorted((r["turn"], r["end"], r["note"]) for r in self.written()), [(0, "not run", no), (1, "not run", no)])
        self.assertEqual(bench.stop, no)

    def test_an_app_that_closes_after_a_429_has_said_so(self):
        bench = self.bench({**self.REFUSED, "closes": True})
        self.assertEqual(bench.run("open-files", True, 0)["note"], "OpenAI answered rate_limited.")
        self.assertEqual(bench.stop, "OpenAI answered rate_limited.")

    def test_the_others_know_of_a_429_before_everything_of_that_one_is_closed(self):
        bench, known, close = self.bench(self.REFUSED), [], Page.close
        with mock.patch.object(Page, "close", lambda page: known.append(bench.stop) or close(page)):
            bench.run("open-files", True, 0)
        self.assertEqual(known, ["OpenAI answered rate_limited."])

    def test_after_a_429_no_app_is_opened(self):
        # Another one may be about to open its own. Each one asks OpenAI for something as it opens.
        bench = self.bench()

        class Desk(prove.Here):
            def __init__(self, *_):
                bench.halt("OpenAI answered rate_limited.", now=True)

        with mock.patch.object(prove, "Desk", Desk), mock.patch.object(prove, "Here", Desk):
            run = bench.run("open-files", True, 0)
        self.assertEqual((run["end"], run["note"], bench.spent), ("not run", "OpenAI answered rate_limited.", 0))

    def test_a_site_that_takes_it_for_a_robot_says_nothing_about_the_recipe(self):
        # Before anything is asked for, and when the page that asks about it came up in the middle of the task.
        for robot, requests in (([True], 0), ([None, True], 1)):
            with self.subTest(robot):
                bench = self.bench(task={"check": [{"url": "nowhere"}]})
                bench.tasks["other"] = {**bench.tasks["open-files"], "check": []}
                Page.robot = list(robot)
                run = bench.run("open-files", True, 0)
                self.assertEqual((run["ok"], run["end"], run["requests"]), (False, "not run", requests))
                self.assertIn("robot", run["note"])
                # It is so for hours: neither that one is tried again nor the others of that recipe.
                self.assertAlmostEqual(bench.spent, 0.005)
                self.assertIsNone(bench.run("open-files", False, 1))
                # And it is not this computer, even with two in a row: the ones of other sites go on.
                self.assertEqual(bench.run("other", True, 0)["end"], "not run")
                self.assertIsNone(bench.stop)
        # What is done is done, whatever another tab asks.
        Page.robot = [None, True]
        self.assertTrue(self.bench().run("open-files", True, 0)["ok"])

    def test_when_two_in_a_row_cannot_be_run_no_more_are_tried(self):
        bench = self.bench()
        with mock.patch.object(Page, "opens", False):
            run = bench.run("open-files", True, 0)
            self.assertEqual((run["end"], run["note"], bench.stop), ("not run", "TimeoutError: the page did not load", None))
            bench.run("open-files", True, 1)
        self.assertIn("the page did not load", bench.stop)
        # What the app had spent when the browser did not open is spent: twice in each one.
        self.assertAlmostEqual(bench.spent, 0.02)
        self.assertEqual([r["end"] for r in self.written()], ["not run", "not run"])

    def test_nothing_begins_without_the_money_for_it(self):
        bench = self.bench(budget=prove.A_RUN * 1.05)
        self.assertTrue(bench.run("open-files", True, 0)["ok"])
        self.assertIsNone(bench.run("open-files", True, 1))
        self.assertIn("--budget", bench.stop)
        self.assertEqual(len(self.written()), 1)
        # The app has its own limit, in the prices that it knows: the ones of the fast tier. It looks at it before each request:
        # there has to be enough left for that one.
        settings = (self.work / "runs/open-files-with-0/skydive-for-all.conf").read_text(encoding="utf-8")
        self.assertIn(f"budget_usd = {prove.A_RUN * 2 - prove.A_REQUEST:.2f}\n", settings)
        self.assertIn(f"max_steps = {prove.MOST_REQUESTS}\n", settings)
        self.assertIn("tier = \n", settings)

    def test_the_fast_tier_is_paid_and_counted_as_such(self):
        bench = self.bench(tier="fast")
        self.assertEqual(bench.run("open-files", True, 0)["usd"], 0.01)
        settings = (self.work / "runs/open-files-with-0/skydive-for-all.conf").read_text(encoding="utf-8")
        self.assertIn("tier = fast\n", settings)
        self.assertIn(f"budget_usd = {prove.A_RUN - prove.A_REQUEST:.2f}\n", settings)

    def test_several_at_once_do_not_count_on_the_same_money(self):
        bench = self.bench(lanes=2, budget=prove.A_RUN * 1.9)
        lanes = [threading.Thread(target=bench.run, args=("open-files", True, turn)) for turn in range(4)]
        for lane in lanes:
            lane.start()
        for lane in lanes:
            lane.join()
        self.assertEqual((len(self.written()), Page.most_open), (4, 1))

    def test_when_this_program_breaks_nothing_else_is_paid_for(self):
        bench = self.bench()
        with mock.patch.object(bench, "record", self.work / "nowhere/runs.jsonl"), self.assertRaises(FileNotFoundError):
            bench.run("open-files", True, 0)
        self.assertIn("broke", bench.stop)
        self.assertIsNone(bench.run("open-files", True, 1))

    def test_every_run_has_a_screen_with_nothing_of_the_one_before(self):
        screens = []

        class Desk(prove.Here):
            def __init__(self, *_):
                screens.append("open")
                self.number = len(screens) - 1

            def close(self):
                screens[self.number] = "closed"

        with mock.patch.object(prove, "Desk", Desk), mock.patch.object(prove, "SYSTEM", "linux"):
            bench = self.bench()
            self.assertTrue(bench.run("open-files", True, 0)["ok"])
            self.assertEqual(screens, ["closed"])
            with mock.patch.object(Page, "opens", False):
                bench.run("open-files", True, 1)
            self.assertEqual(screens, ["closed"] * 3)

    def test_a_browser_that_is_not_there_at_the_end_is_a_task_that_is_not_done(self):
        bench = self.bench()
        with mock.patch.object(Page, "urls_are", None):
            run = bench.run("open-files", True, 0)
        self.assertEqual((run["ok"], run["end"], run["urls"]), (False, "finished", []))
        self.assertIn("the browser closed", run["looked"])

    def test_another_app_in_the_port_is_not_the_one_that_was_opened(self):
        class Other(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_error(401)

            def log_message(self, *_):
                pass

        bench = self.bench()
        with http.server.HTTPServer(("127.0.0.1", bench.args.port), Other) as other:
            threading.Thread(target=other.serve_forever, daemon=True).start()
            run = bench.run("open-files", True, 0)
            other.shutdown()
        self.assertEqual(run["end"], "not run")
        self.assertIn("the app did not start", run["note"])

    def test_an_app_that_took_another_port_is_found(self):
        # Any connection of the computer can have the one of its settings. The app says which one it took.
        own, door = free_port(), '(home / "token")'
        app = self.app.read_text(encoding="utf-8").replace('int(settings["port"])', str(own))
        self.app.write_text(app.replace(door, f'(home / "port").write_text("{own}")\n{door}'), encoding="utf-8")
        with mock.patch.object(prove, "TO_OPEN", 3):
            self.assertEqual(self.bench().run("open-files", True, 0)["end"], "finished")

    def test_an_app_that_takes_long_to_open_is_not_waited_for_without_end(self):
        self.app.write_text("#!/bin/sh\nexec sleep 40\n", encoding="utf-8")
        with mock.patch.object(prove, "TO_OPEN", 0.3):
            run = self.bench().run("open-files", True, 0)
        self.assertEqual((run["end"], run["note"]), ("not run", "the app did not start in 0.3 s: is it already open?"))

    def test_a_program_that_does_not_want_to_end_is_ended(self):
        process = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
        prove.ended(process, 0.1)
        self.assertIsNotNone(process.poll())

    def test_why_the_app_does_not_listen_is_said(self):
        # On Windows there are ports that nobody has and that nobody can open. The app goes on, and writes it down.
        self.app.write_text("#!/bin/sh\nmkdir \"$XDG_DATA_HOME/skydive-for-all/logs\"\necho '{\"event\": \"entry_failed\", \"error\": \"access denied\"}' "
                            "> \"$XDG_DATA_HOME/skydive-for-all/logs/a.jsonl\"\nexec sleep 40\n", encoding="utf-8")
        with mock.patch.object(prove, "TO_OPEN", 1):
            run = self.bench().run("open-files", True, 0)
        self.assertEqual((run["end"], run["note"]), ("not run", "the app did not start in 1 s: access denied"))

    def test_an_app_that_closes_is_not_waited_for(self):
        self.app.write_text("#!/bin/sh\necho It is already running.\n", encoding="utf-8")
        run = self.bench().run("open-files", True, 0)
        self.assertEqual((run["end"], run["note"]), ("not run", "the app did not start: It is already running."))

    def test_if_the_computer_cannot_be_prepared_nothing_is_touched(self):
        left = self.work / "left"
        after = [[sys.executable, "-c", f"open({str(left)!r}, 'w')"]]
        no = [[sys.executable, "-c", "print('it is there already'); raise SystemExit(1)"]]
        run = self.bench(task={"before": no, "after": after}).run("open-files", True, 0)
        self.assertEqual((run["end"], left.exists()), ("not run", False))
        self.assertIn("it is there already", run["note"])
        self.assertTrue(self.bench(task={"after": after}).run("open-files", True, 0)["ok"])
        self.assertTrue(left.exists())

    def test_a_check_that_cannot_be_done_is_not_a_task_that_is_not_done(self):
        run = self.bench(task={"check": [{"run": ["/nonexistent/program"], "gives": "x"}]}).run("open-files", True, 0)
        self.assertEqual(run["end"], "not run")
        self.assertIn("/nonexistent/program", run["note"])

    def test_what_is_open_in_an_editor_does_not_spoil_a_run(self):
        with mock.patch.object(prove.shutil, "copytree", side_effect=PermissionError("in use")):
            self.assertTrue(self.bench().run("open-files", True, 0)["ok"])
        self.assertIn("in use", self.said.getvalue())

    def test_what_windows_has_not_let_go_yet_is_waited_for(self):
        bench, real, times = self.bench(), prove.shutil.rmtree, []
        bench.run("open-files", True, 0)

        def rmtree(folder, *more):
            times.append(folder)
            if len(times) < 3:
                raise PermissionError("in use")
            real(folder, *more)

        with mock.patch.object(prove.shutil, "rmtree", rmtree):
            self.assertTrue(bench.run("open-files", True, 1)["ok"])
        self.assertEqual(times[0], times[2])
        # But not forever.
        with mock.patch.object(prove.shutil, "rmtree", side_effect=PermissionError("in use")), mock.patch.object(prove, "TO_LET_GO", 0.1):
            run = bench.run("open-files", True, 2)
        self.assertEqual((run["end"], run["note"]), ("not run", "PermissionError: in use"))

    def test_on_windows_what_is_opened_is_a_copy_with_data_of_its_own(self):
        # There, the data of the app are next to it: the ones of whoever has it, next to the one that is tested.
        opened = []
        with (mock.patch.object(prove, "SYSTEM", "windows"), mock.patch.object(prove, "once_open", return_value=True),
              mock.patch.object(prove.subprocess, "Popen", lambda line, **more: opened.append(pathlib.Path(line[0])) or mock.Mock())):
            app = prove.App(self.app, self.work / "lane", {"port": free_port()}, {}, None)
        self.assertEqual([(one.parent, one.read_bytes()) for one in opened], [(app.data.parent, self.app.read_bytes())])
        self.assertIn(self.work / "lane", opened[0].parents)

    def test_one_that_is_interrupted_while_it_opens_is_not_left_open(self):
        opened, real = [], subprocess.Popen

        def program(*line, **more):
            opened.append(real(*line, **more))
            return opened[-1]

        with (mock.patch.object(prove.subprocess, "Popen", program), mock.patch.object(prove, "once_open", side_effect=KeyboardInterrupt),
              self.assertRaises(KeyboardInterrupt)):
            prove.App(self.app, self.work / "lane", {"port": free_port()}, os.environ, None)
        self.assertIsNotNone(opened[0].poll())

    def test_one_that_is_not_given_here_any_more_is_given_in_its_test(self):
        bench = self.bench()
        bench.recipes[0]["systems"] = [s for s in prove.SYSTEMS if s != prove.SYSTEM]
        self.assertEqual(bench.run("open-files", True, 0)["given"], ["open-files"])

    def test_the_ones_that_wait_are_only_given_in_their_own_test(self):
        bench = self.bench({**self.WENT_WELL, "finds": "other"})
        self.assertEqual(bench.run("open-files", True, 0)["given"], [])
        bench.recipes[1]["proof"] = [Settled.PROOF]
        self.assertEqual(bench.run("open-files", True, 1)["given"], ["other"])

    def test_an_app_with_another_model_is_not_taken_for_this_one(self):
        with mock.patch.object(prove, "MODEL", "gpt-5"):
            bench = self.bench()
            self.assertEqual(bench.run("open-files", True, 0)["end"], "not run")
        self.assertIn("gpt-6.1-terra", bench.stop)

    def test_what_is_on_the_screen_is_looked_at_before_paying(self):
        bench = self.bench()
        with mock.patch.dict(os.environ, {"SEEN": '{"end": "finished"}'}):
            bench.look(["open-files"])
        self.assertEqual((bench.running, bench.lanes.qsize()), (0, 1))
        seen = '{"end": "failed", "reason": "foreignScreen", "note": "explorer (Shell_TrayWnd)"}'
        with mock.patch.dict(os.environ, {"SEEN": seen}), self.assertRaisesRegex(SystemExit, "Shell_TrayWnd"):
            bench.look(["open-files", "other"])
        self.assertEqual(self.written(), [])
        # A site that shows nothing to a robot says it only of its own recipe.
        bench.tasks["other"] = {**bench.tasks["open-files"], "check": []}
        Page.robot = [True, None]
        with mock.patch.dict(os.environ, {"SEEN": '{"end": "finished"}'}):
            bench.look(["open-files", "other"])
        self.assertEqual(bench.shut, {"open-files"})

    def test_what_is_kept_ignores_itself_in_a_folder_of_its_own(self):
        prove.made(self.work / "new")
        self.assertEqual((self.work / "new/.gitignore").read_text(encoding="utf-8"), "*\n")
        # Also in one that began without it.
        (self.work / "old/runs").mkdir(parents=True)
        (self.work / "old/runs.jsonl").touch()
        prove.made(self.work / "old")
        self.assertTrue((self.work / "old/.gitignore").exists())

    def test_in_a_folder_of_somebody_only_what_is_kept_is_ignored(self):
        (self.work / "notes.txt").touch()
        (self.work / ".gitignore").write_text("*.key", encoding="utf-8")
        for _ in range(2):
            prove.made(self.work)
        kept = ("runs/shop-search-with-0/last.jpg", "runs.jsonl", "missing.json", "lane47830/profile/of somebody")
        for file in kept:
            (self.work / file).parent.mkdir(parents=True, exist_ok=True)
            (self.work / file).touch()
        self.assertEqual((self.work / ".gitignore").read_text(encoding="utf-8").splitlines(), ["*.key", "/runs/", "/runs.jsonl", "/missing.json", "/lane*/"])
        subprocess.run(["git", "init", "--quiet", self.work], check=True)
        ignored = subprocess.run(["git", "-C", self.work, "check-ignore", *kept, "notes.txt"], capture_output=True, encoding="utf-8", check=False)
        self.assertEqual(ignored.stdout.splitlines(), list(kept))

    def test_a_picture_of_what_is_not_of_the_test_is_not_kept(self):
        self.bench().run("open-files", True, 0)
        kept = self.work / "runs/open-files-with-0"
        self.assertTrue((kept / "last.jpg").exists())
        self.assertFalse((kept / "token").exists())
        self.bench({"result": {"end": "failed", "reason": "foreignScreen", "note": "a window"}}).run("open-files", True, 0)
        self.assertFalse((kept / "last.jpg").exists())


class SeveralRuns(unittest.TestCase):
    def test_two_of_these_programs_with_other_ports_share_no_folder(self):
        used = []
        for port in (47800, 47810):
            args = argparse.Namespace(lanes=2, port=port, work=pathlib.Path("work"), simulated=True)
            bench = prove.Bench(args, [], {}, None)
            used += [bench.lanes.get() for _ in range(2)]
        self.assertEqual(len({folder for folder, *_ in used}), 4)
        self.assertEqual(len({port for _, *ports in used for port in ports}), 8)

    def test_on_a_mac_nothing_is_opened_without_the_permissions(self):
        # The app would ask for them, and before that it takes them away from the one that is installed.
        for keys, screen, missing in ((False, True, "terminal Accessibility,"), (True, False, "terminal Screen Recording,"),
                                      (False, False, "terminal Accessibility and Screen Recording,")):
            system = mock.Mock(AXIsProcessTrusted=lambda k=keys: k, CGPreflightScreenCaptureAccess=lambda s=screen: s)
            with (mock.patch.object(prove.ctypes, "CDLL", return_value=system), mock.patch.object(prove, "SYSTEM", "mac"),
                  mock.patch.object(prove, "Bench") as bench, self.assertRaisesRegex(SystemExit, missing)):
                prove.play(argparse.Namespace(lanes=1, simulated=True), [RECIPE], {}, [(RECIPE["name"], True, 0)], None)
            bench.assert_not_called()

    def test_on_a_mac_of_somebody_nothing_is_opened_with_the_dock_in_sight(self):
        # It has the windows that are minimized, in small, and the last documents. The app lets it through, as it is always
        # there. If nobody ever hid it, macOS has no setting to read.
        for says, clean, begins in (("1", False, True), ("0", False, False), ("The domain/default pair … does not exist", False, False),
                                    ("0", True, True)):
            bench = mock.Mock(spent=0.0, stop=None)
            with (mock.patch.object(prove, "not_permitted", list), mock.patch.object(prove, "SYSTEM", "mac"),
                  mock.patch.object(prove, "command", return_value=says) as asked, mock.patch("builtins.print"),
                  mock.patch.object(prove, "Bench", return_value=bench),
                  contextlib.nullcontext() if begins else self.assertRaisesRegex(SystemExit, "Dock")):
                prove.play(argparse.Namespace(lanes=1, simulated=True, clean=clean), [RECIPE], {}, [(RECIPE["name"], True, 0)], None)
            self.assertEqual((bench.look.called, bench.run.called), (begins, begins), says)
            self.assertIn(asked.mock_calls, ([], [mock.call(["defaults", "read", "com.apple.dock", "autohide"])]))

    def test_the_screen_and_the_credit_are_looked_at_before_paying_for_anything(self):
        for system, credit, ends in (("linux", True, ["credit", "run", "credit"]), ("windows", True, ["look", "credit", "run", "credit"]),
                                     ("linux", False, ["credit"])):
            did = []
            bench = mock.Mock(spent=0.0, stop=None, cut=False, look=lambda name: did.append("look"),
                              run=lambda *job: did.append("run"))
            with (mock.patch.object(prove, "Bench", return_value=bench), mock.patch.object(prove, "SYSTEM", system),
                  mock.patch.object(prove, "ask_openai", lambda key: did.append("credit") or credit), mock.patch("builtins.print"),
                  contextlib.nullcontext() if credit else self.assertRaisesRegex(SystemExit, "credit")):
                prove.play(argparse.Namespace(lanes=1, simulated=False), [RECIPE], {}, [(RECIPE["name"], True, 0)], None)
            self.assertEqual(did, ends)

    def test_what_was_paid_for_is_judged_also_when_the_credit_ends(self):
        # Each run knows whether it was refused. After a 429, OpenAI is not asked again.
        for cut, asked in ((True, 1), (False, 2)):
            credit = iter([True, False])
            bench = mock.Mock(spent=0.0, stop="OpenAI answered quota_exceeded." if cut else None, cut=cut)
            with (mock.patch.object(prove, "Bench", return_value=bench), mock.patch.object(prove, "SYSTEM", "linux"),
                  mock.patch.object(prove, "ask_openai", side_effect=credit) as ask, contextlib.redirect_stdout(io.StringIO()) as said):
                prove.play(argparse.Namespace(lanes=1, simulated=False), [RECIPE], {}, [(RECIPE["name"], True, 0)], None)
            self.assertEqual(ask.call_count, asked)
            self.assertIn("quota_exceeded" if cut else "no credit", said.getvalue())

    def played(self, turns, wait=None):
        """What is run when the first one is halfway and that happens."""
        ran = []

        class Slow:
            stop, spent, key = None, 0.0, None

            def __init__(self, *_):
                pass

            def run(self, name, with_it, turn):
                if self.stop:
                    return
                ran.append(turn)
                started.set()
                go_on.wait(1)
                if turns[turn] is not None:
                    raise turns[turn]

            def interrupted(self):
                self.stop = "Interrupted"

            def halt(self, why):
                self.stop = why

        started, go_on = threading.Event(), threading.Event()
        real, calls = prove.concurrent.futures.wait, []

        def waited(*args, **more):
            calls.append(more["timeout"])
            if len(calls) == 1 and wait:
                started.wait(5)
                raise wait
            go_on.set()
            return real(*args, **more)

        with (mock.patch.object(prove, "Bench", Slow), mock.patch("builtins.print"), mock.patch.object(prove, "SYSTEM", "linux"),
              mock.patch.object(prove.concurrent.futures, "wait", waited)):
            args = argparse.Namespace(lanes=1, simulated=True)
            jobs = [(RECIPE["name"], True, turn) for turn in range(len(turns))]
            try:
                prove.play(args, [RECIPE], {}, jobs, None)
            except ValueError as e:
                ran.append(str(e))
        # On Windows, Ctrl+C is only heard between one of them and the next one.
        self.assertLessEqual(max(calls), 1)
        return ran

    def test_when_it_is_interrupted_what_had_begun_ends_and_nothing_else_begins(self):
        self.assertEqual(self.played([None] * 3, KeyboardInterrupt()), [0])

    def test_when_this_program_breaks_it_is_said(self):
        self.assertEqual(self.played([None, ValueError("broken")]), [0, 1, "broken"])


class TheKey(unittest.TestCase):
    def read(self, content):
        with tempfile.TemporaryDirectory() as folder:
            file = pathlib.Path(folder) / "key.txt"
            file.write_bytes(content)
            return prove.own_key(str(file))

    def test_it_is_read_as_any_editor_writes_it(self):
        for content in (b"sk-one", b"sk-one\r\n", b"\xef\xbb\xbfsk-one\n", "sk-one\r\n".encode("utf-16")):
            self.assertEqual(self.read(content), "sk-one")
        with mock.patch.dict(os.environ, {"OPENAI_API_KEY": " sk-two "}):
            self.assertEqual(prove.own_key(None), "sk-two")

    def test_what_the_tool_opens_does_not_receive_the_one_of_the_environment(self):
        # The browser goes to pages of anybody. The app receives it by itself, from this program.
        for file in (None, "a file"):
            with (mock.patch.dict(os.environ, {"OPENAI_API_KEY": "sk-two"}), mock.patch.object(pathlib.Path, "read_bytes", return_value=b"sk-one")):
                self.assertEqual(prove.own_key(file), "sk-one" if file else "sk-two")
                # Without showing the environment, if it fails.
                self.assertFalse("OPENAI_API_KEY" in os.environ)

    def test_one_that_is_not_a_key_is_never_shown(self):
        for content in (b"sk-one\nsk-two", b"key = sk-one", "«sk-one»".encode(), b""):
            with self.assertRaises(SystemExit) as stopped:
                self.read(content)
            self.assertNotIn("sk-", str(stopped.exception))


    def test_without_an_answer_there_is_no_credit(self):
        for trouble in (urllib.error.URLError("no network"), TimeoutError("no answer")):
            with (mock.patch.object(prove.urllib.request, "urlopen", side_effect=trouble),
                  contextlib.redirect_stderr(io.StringIO()) as said):
                self.assertFalse(prove.ask_openai("sk-one"))
            self.assertIn("no ", said.getvalue())
            self.assertNotIn("sk-", said.getvalue())


class Options(unittest.TestCase):
    """What is asked for wrong is said before anything begins."""

    def given(self, *more):
        with mock.patch.object(sys, "argv", ["prove.py", "--app", "a", "--browser", "b", *more]):
            return prove.options()

    def test_names_and_ways(self):
        self.assertEqual(self.given("--only", "one, two").only, ["one", "two"])
        self.assertEqual((self.given().arms, self.given("--arms", "without, with").arms), (None, ["without", "with"]))
        with contextlib.redirect_stderr(io.StringIO()):
            for wrong in (["--arms", "both"], ["--write", "--set", "effort = none"], ["--write", "--simulated"], ["--set", "x"],
                          ["--work", "a#b"], ["--write", "--size", "1280x720"]):
                with self.assertRaises(SystemExit, msg=wrong):
                    self.given(*wrong)
        for name in ("ignored_overlays", "blocked_keys", "blocked_apps"):
            self.assertEqual(self.given("--write", "--set", f"{name} = A").set, {name: "A"})

    def test_what_the_tool_decides_in_each_run_cannot_be_changed(self):
        # The limit of the money, what of the screen goes to the model, or which arm it is.
        guard = {"only_new_windows": "yes", "allowed_apps": "b", "browser_profile": "p", "blocked_apps": "", "blocked_keys": ""}
        bench = prove.Bench.__new__(prove.Bench)
        bench.args, bench.installed = self.given(), []
        with mock.patch.object(prove, "SYSTEM", "mac"), mock.patch.object(prove, "guard", lambda *_: guard):
            its_own = set(bench._settings(1, True, {"in": "es-ES"}, "profile", None)) - prove.OF_THE_PLACE
        self.assertIn("budget_usd", its_own)
        # The app counts the money at the prices of one model, whichever it uses.
        its_own.add("model")
        for name in its_own:
            with contextlib.redirect_stderr(io.StringIO()) as said, self.assertRaises(SystemExit, msg=name):
                self.given("--set", f"{name} = 0")
            self.assertIn(name, said.getvalue())

    def test_only_what_changes_what_is_tested_is_part_of_the_proof(self):
        self.assertEqual(self.given("--set", "ignored_overlays = A", "--set", "blocked_keys = alt+1").where,
                         {"system": prove.SYSTEM, "model": prove.MODEL, "tier": "standard"})
        self.assertEqual(self.given("--set", "effort = none").where,
                         {"system": prove.SYSTEM, "model": prove.MODEL, "tier": "standard", "set": {"effort": "none"}})
        self.assertEqual(self.given("--simulated").where, {"system": prove.SYSTEM, "model": "simulated", "tier": "standard"})
        # The model does not see the same on another screen.
        self.assertEqual(self.given("--size", "1280x720").where["set"], {"size": "1280x720"})


class WhatToRun(unittest.TestCase):
    CATALOG = [dict(RECIPE, name="a", proof=[Settled.PROOF]), dict(RECIPE, name="b", proof=[]),
               dict(RECIPE, name="c", systems=[s for s in prove.SYSTEMS if s != prove.SYSTEM]),
               dict(RECIPE, name="d", systems=[s for s in prove.SYSTEMS if s != prove.SYSTEM], not_on={prove.SYSTEM: "it fails"})]
    WHERE = dict(WHERE, system=prove.SYSTEM)

    def jobs(self, tasks=None, **more):
        tasks = tasks or {name: TASK for name in "abcd"}
        args = argparse.Namespace(**{"only": [], "arms": None, "runs": None, "first": 0, "clean": False, "where": self.WHERE, **more})
        with contextlib.redirect_stdout(io.StringIO()):
            chosen = prove.choose(args, self.CATALOG, tasks)
        return [r["name"] for r in chosen], prove.plan(args, chosen, tasks)

    def test_also_the_ones_that_failed_here(self):
        self.assertEqual(self.jobs()[0], ["a", "b", "d"])

    def test_without_it_only_what_is_not_known(self):
        jobs = self.jobs()[1]
        self.assertEqual([name for name, with_it, _ in jobs if with_it], ["a", "b", "d"] * 3)
        self.assertEqual({name for name, with_it, _ in jobs if not with_it}, {"b", "d"})
        self.assertEqual({with_it for _, with_it, _ in self.jobs(arms=["with"])[1]}, {True})

    def test_every_sentence_is_asked(self):
        tasks = {name: dict(TASK, say=TASK["say"] * 5) for name in "abcd"}
        self.assertEqual([turn for _, _, turn in self.jobs(tasks, only=["a"], arms=["with"])[1]], [0, 1, 2, 3, 4])
        self.assertEqual([turn for _, _, turn in self.jobs(tasks, only=["a"], arms=["with"], runs=2, first=3)[1]], [3, 4])
        # The same line with the number of the first one goes on from there, and ends where it was going to end.
        self.assertEqual([turn for _, _, turn in self.jobs(tasks, only=["a"], arms=["with"], first=3)[1]], [3, 4])
        self.assertEqual(self.jobs(tasks, runs=0)[1], [])

    def test_the_command_of_each_version_can_end_with_the_money_that_it_has(self):
        with mock.patch.object(sys, "argv", ["prove.py", "--app", "a", "--browser", "b"]):
            args = prove.options()
        jobs = prove.plan(args, prove.load(prove.CATALOG)["recipes"], prove.tasks_of("linux"))
        self.assertLess(len(jobs) * prove.USUALLY + 2 * prove.A_RUN, args.budget)

    def test_a_name_that_is_not_one_is_said(self):
        for name in ("nobody", "c"):
            with self.assertRaisesRegex(SystemExit, name):
                self.jobs(only=["a", name])

    def test_what_opens_other_programs_waits_for_a_computer_without_anybodys_data(self):
        tasks = {name: dict(TASK, programs=["explorer"]) if name == "b" else TASK for name in "abcd"}
        with mock.patch.object(prove, "SYSTEM", "windows"):
            self.assertNotIn("b", self.jobs(tasks)[0])
            self.assertIn("b", self.jobs(tasks, clean=True)[0])
        with mock.patch.object(prove, "SYSTEM", "linux"):
            self.assertIn("b", self.jobs(tasks)[0])


class OwnFiles(unittest.TestCase):
    """The ones that go with this program."""

    def test_every_recipe_has_a_task_that_can_be_tested(self):
        tasks = prove.load(prove.TASKS)
        catalog, pending = prove.load(prove.CATALOG), prove.load(prove.PENDING)
        names = [r["name"] for r in catalog["recipes"] + pending["recipes"]]
        self.assertEqual(sorted(names), sorted(set(names)))
        self.assertEqual(sorted(names), sorted(tasks))
        for recipe in pending["recipes"]:
            self.assertTrue(recipe["why"] and recipe["steps"] and recipe["sources"], recipe["name"])
        for system in prove.SYSTEMS:
            when = [r["when"] for r in catalog["recipes"] + pending["recipes"] if system in r.get("systems", prove.SYSTEMS)]
            self.assertEqual(len(when), len(set(when)), "by it the tool knows which one the app gave")
        for name, system in ((name, system) for name in names for system in prove.SYSTEMS):
            with self.subTest(name, system=system):
                # A key with a mistake would be a check that nobody does.
                self.assertLessEqual(set(tasks[name]), prove.OF_A_TASK | {"on"})
                task = prove.tasks_of(system)[name]
                self.assertLessEqual(set(task), prove.OF_A_TASK)
                self.assertTrue(task["check"])
                for check in task["check"]:
                    self.assertTrue(set(check) and set(check) <= prove.OF_A_CHECK, check)
                for turn in range(len(task["say"])):
                    self.assertNotRegex(json.dumps(prove.asked(task, turn)), r"\{[a-z]+\}")
                self.assertGreaterEqual(len({say["in"] for say in task["say"]}), 3)
                for file in task.get("replicas", {}).values():
                    self.assertTrue((prove.REPLICAS / file).is_file(), file)

    def test_no_date_of_a_task_will_be_in_the_past(self):
        self.assertTrue(all("{month}" in say["text"] and "{year}" in say["text"] for say in prove.load(prove.TASKS)["hotels"]["say"]))

    def test_nothing_is_typed_after_a_shortcut_that_other_keyboards_do_not_have(self):
        """«/» is Shift and 7 on a Spanish keyboard: a shortcut with a sign may do nothing, and what comes next in the same
        step would be written in whatever is in front. A letter is always that letter."""
        for recipe in prove.load(prove.CATALOG)["recipes"] + prove.load(prove.PENDING)["recipes"]:
            for step in recipe["steps"]:
                before = step.split("type ")[:-1]
                for keys in re.findall(r"(?:\w+\+)+[^\s,;)]+", " ".join(before)):
                    self.assertTrue(keys.rsplit("+", 1)[-1].isalnum(), f"{recipe['name']}: {keys}")

    def test_no_local_copy_makes_a_text_of_the_keys(self):
        """The keys do not say what a program types on Windows, and on macOS they say it by groups of letters: only a field
        has all of them."""
        for page in prove.REPLICAS.glob("*.html"):
            self.assertNotRegex(page.read_text(encoding="utf-8"), r"\+=?\s*e\.key\b", page.name)

    def test_the_files_are_written_as_the_program_writes_them(self):
        for path in (prove.CATALOG, prove.PENDING):
            self.assertEqual(path.read_text(encoding="utf-8"), prove.written(prove.load(path)), path.name)
            for recipe in prove.load(path)["recipes"]:
                self.assertEqual(list(recipe), sorted(recipe, key=prove.OF_A_RECIPE.index), recipe["name"])

    def test_one_with_a_shortcut_that_is_blocked_waits_for_a_computer_without_anybodys_data(self):
        """It would fail there without having been tried, and `--write` would take it out of that system."""
        own = {"windows": "ctrl", "mac": "cmd"}
        waits = {system: set() for system in own}
        for recipe in prove.load(prove.CATALOG)["recipes"] + prove.load(prove.PENDING)["recipes"]:
            for system in own.keys() & set(recipe.get("systems", prove.SYSTEMS)):
                keys = re.findall(r"\bkey (\S+?)(?=[\s,;)]|$)", " ".join(recipe["steps"]).replace("mod+", f"{own[system]}+"))
                if set(keys) & set(prove.OTHER_WINDOWS[system].split(", ")):
                    waits[system].add(recipe["name"])
                    self.assertTrue(prove.tasks_of(system)[recipe["name"]].get("programs"), f"{recipe['name']} on {system}")
        self.assertEqual(waits, {system: {"page-to-pdf", "calendar-event"} for system in own}, "these are the ones that have one")
        for name in waits["mac"]:
            self.assertNotIn("programs", prove.tasks_of("linux")[name])

    def test_each_proof_is_of_the_recipe_and_the_task_as_they_are(self):
        for recipe in prove.load(prove.CATALOG)["recipes"]:
            for proof in recipe["proof"]:
                # All of the ones that have to be proven again are said, and not only the first one.
                with self.subTest(recipe["name"], system=proof["system"]):
                    task = prove.tasks_of(proof["system"])[recipe["name"]]
                    self.assertEqual((proof["recipe"], proof["task"]), (prove.mark(recipe, task), prove.mark(None, task)))
                    # With each of its requests, at least once.
                    self.assertGreaterEqual(proof["with"]["runs"], len(task["say"]))


if __name__ == "__main__":
    unittest.main()
