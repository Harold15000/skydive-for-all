"""Tests of what decides whether a recipe goes out, without a browser or a model:

    python3 -m unittest discover tools/catalog
"""

import argparse
import contextlib
import copy
import io
import json
import pathlib
import sqlite3
import sys
import tempfile
import threading
import unittest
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
            **WHERE, "app": "0.2.1", "date": "2026-12-23",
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

    def test_it_has_to_be_found_by_what_was_said(self):
        proof, why, enough = prove.verdict(RECIPE, TASK, three(True, given=[]) + three(False), WHERE)
        self.assertIsNone(proof)
        self.assertIn("Open my files.", why)
        self.assertTrue(enough)

    def test_it_takes_three_of_each_to_say_anything(self):
        for runs, why in ((three(True)[:2] + three(False), "2 times with it"), (three(True), "0 times without it")):
            self.assertEqual(prove.verdict(RECIPE, TASK, runs, WHERE), (None, f"tested {why}, and it takes 3", False))

    def test_only_the_runs_of_these_steps_in_this_place_count(self):
        others = [
            *three(True, recipe=dict(RECIPE, steps=["key mod+t"]), ok=False),
            *three(True, system="windows", ok=False),
            *three(True, model="another", ok=False),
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

    def test_the_first_time_on_another_system_they_are_the_ones_of_where_it_was_proven(self):
        there = dict(WHERE, system="windows")
        shipped = dict(RECIPE, proof=[prove.verdict(RECIPE, TASK, three(True) + three(False), WHERE)[0]])
        proof, _, _ = prove.verdict(shipped, TASK, three(True, system="windows"), there)
        self.assertEqual((proof["system"], proof["with"]["runs"]), ("windows", 3))
        self.assertEqual(proof["without"], {**shipped["proof"][0]["without"], "system": "linux"})
        # The seconds of another computer do not say that it is quicker, neither now nor in the next version.
        slow = three(True, system="windows", requests=4, seconds=1.0)
        for proofs in (shipped["proof"], [*shipped["proof"], proof]):
            self.assertIn("no better", prove.verdict(dict(RECIPE, proof=proofs), TASK, slow, there)[1])

    def test_what_was_measured_without_it_stands_when_its_steps_change(self):
        fixed = dict(RECIPE, steps=["key mod+t", "type {place}\\n"])
        proof, _, _ = prove.verdict(fixed, TASK, three(True, recipe=fixed) + three(False), WHERE)
        self.assertEqual(proof["without"]["runs"], 3)

    def test_the_mark_changes_with_what_is_tested_and_not_with_the_rest(self):
        mark = prove.mark(RECIPE, TASK)
        self.assertEqual(mark, prove.mark(dict(RECIPE, id="f1", why="", sources=[], proof=[]), TASK))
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
        self.assertEqual(sorted(shipped["systems"]), ["linux", "mac", "windows"])
        self.assertNotIn("not_on", shipped)

    def test_without_a_proof_left_it_waits_again_and_keeps_its_number(self):
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        prove.settle(self.catalog, self.pending, "open-files", "linux", None, "it works 1 of 3 times")
        self.assertEqual(self.catalog, {"next": 8, "recipes": []})
        waiting = self.pending["recipes"][0]
        self.assertEqual((waiting["id"], waiting["why"]), ("f7", "it works 1 of 3 times"))
        self.assertNotIn("proof", waiting)
        prove.settle(self.catalog, self.pending, "open-files", "linux", self.PROOF, "")
        self.assertEqual((self.catalog["next"], self.catalog["recipes"][0]["id"]), (8, "f7"))


class Written(unittest.TestCase):
    def test_nothing_is_written_until_there_are_enough_runs(self):
        proof = dict(Settled.PROOF, system=prove.SYSTEM, model=prove.MODEL)
        shipped = {"id": "f1", **{k: v for k, v in RECIPE.items() if k != "why"}, "proof": [proof]}
        waiting = dict(RECIPE, name="wait-files", steps=["key f5"], why="needs a Mac")
        here = {"system": prove.SYSTEM, "model": prove.MODEL}
        for runs, catalog, pending in (
            ([run(True, **here)], [shipped], [waiting]),
            (three(True, ok=False, **here), [], [waiting, {**shipped, "why": mock.ANY}]),
        ):
            with tempfile.TemporaryDirectory() as folder:
                work = pathlib.Path(folder)
                files = {"CATALOG": {"next": 2, "recipes": [shipped]}, "PENDING": {"recipes": [waiting]},
                         "TASKS": {"open-files": TASK, "wait-files": TASK}}
                for name, value in files.items():
                    (work / name).write_text(json.dumps(value), encoding="utf-8")
                (work / "runs.jsonl").write_text("".join(json.dumps(r) + "\n" for r in runs), encoding="utf-8")
                called = ["prove.py", "--app", "a", "--browser", "b", "--runs", "0", "--write", "--work", folder]
                places = {name: work / name for name in files}
                for more in ([], ["--pending"]):
                    with (mock.patch.multiple(prove, **places), mock.patch.object(sys, "argv", called + more),
                          contextlib.redirect_stdout(io.StringIO()), self.assertRaises(SystemExit)):
                        prove.main()
                self.assertEqual(prove.load(work / "CATALOG")["recipes"], catalog)
                left = prove.load(work / "PENDING")["recipes"]
                self.assertEqual(left, [{k: v for k, v in r.items() if k != "proof"} for r in pending])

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


    def opened(self, focus):
        """What it asks the browser for to open two pages, when the first one says that about the keyboard."""
        asked = []
        one = browser.Browser.__new__(browser.Browser)
        one.pages = {"first": "page of first", "second": "page of second"}
        one.tabs = lambda: [{"targetId": "blank", "url": "about:blank"}]

        def call(method, params, page=None):
            asked.append((method, params.get("url") or params["targetId"], page))
            return {"targetId": "first" if len(asked) == 1 else "second"}

        one.call = call
        one.evaluate = lambda script, site=None: focus if "hasFocus" in script else "complete"
        one.open(["about:blank"])
        self.assertEqual(asked, [])
        one.open(["https://a.example/", "https://b.example/?c#d"])
        return asked

    def test_the_pages_of_the_beginning_go_in_new_tabs_where_the_keyboard_is_in_the_page(self):
        # Not with its address from the start: the page would be asked for before the local copies are in place. And not from
        # a blank one, where the keyboard is in the address bar and can stay there.
        self.assertEqual(self.opened(focus=True), [
            ("Target.createTarget", "data:,", None), ("Page.navigate", "https://a.example/", "page of first"),
            ("Target.createTarget", "data:,", None), ("Page.navigate", "https://b.example/?c#d", "page of second"),
            ("Target.closeTarget", "blank", None),
        ])

    def test_nothing_is_measured_while_the_keyboard_is_out_of_the_page(self):
        with mock.patch.object(browser, "TO_FOCUS", 0.1), self.assertRaisesRegex(TimeoutError, "in front"):
            self.opened(focus=False)


class OnSomebodysComputer(unittest.TestCase):
    """There, the tests share the screen, the keyboard and the programs of whoever has it."""

    def test_only_what_the_test_opens_is_shown_or_touched(self):
        profile = pathlib.PureWindowsPath("C:\\lab\\profile")
        browser = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe"
        recipes = [dict(RECIPE, app="WhatsApp"), dict(RECIPE, app="Slack"), RECIPE]
        guard = prove.guard("windows", browser, profile, recipes, ["SystemSettings"])
        self.assertEqual(guard["only_new_windows"], "yes")
        self.assertEqual(guard["allowed_apps"], "msedge, SystemSettings")
        self.assertEqual(guard["browser_profile"], "C:\\lab\\profile")
        # Never what has an account in it: the program that is installed, or the browser as the menu opens it.
        self.assertEqual(guard["blocked_apps"], "chromium, google chrome, microsoft edge, slack, whatsapp")
        self.assertIn("alt+tab", guard["blocked_keys"])

    def test_a_task_that_needs_a_program_waits_until_it_is_allowed(self):
        self.assertEqual(prove.not_allowed({"programs": ["systemsettings"]}, []), ["systemsettings"])
        self.assertEqual(prove.not_allowed({"programs": ["systemsettings"]}, ["SystemSettings"]), [])
        self.assertEqual(prove.not_allowed({}, []), [])


class ATask(unittest.TestCase):
    def test_what_changes_in_each_sentence_is_put_wherever_it_is_named(self):
        task = {"say": [{"in": "es-ES", "text": "Uno", "n": 1}, {"in": "en-US", "text": "Two", "n": 2}],
                "before": [["set", "{n}"]], "check": [{"js": "x === {n}"}]}
        said, asked = prove.asked(task, 3)
        self.assertEqual(said["text"], "Two")
        self.assertEqual(asked, {"before": [["set", "2"]], "check": [{"js": "x === 2"}], "after": []})


class SeveralRuns(unittest.TestCase):
    def test_two_of_these_programs_with_other_ports_share_no_folder(self):
        with mock.patch.object(prove, "SYSTEM", "windows"), mock.patch.dict(prove.os.environ, {"OPENAI_API_KEY": "none"}):
            used = []
            for port in (47800, 47810):
                bench = prove.Bench(argparse.Namespace(lanes=2, port=port, work=pathlib.Path("work"), key_file=None), [], {})
                used += [bench.lanes.get() for _ in range(2)]
        self.assertEqual(len({folder for folder, *_ in used}), 4)
        self.assertEqual(len({port for _, one, two, _ in used for port in (one, two)}), 8)

    def test_when_it_is_interrupted_what_had_begun_ends_and_nothing_else_begins(self):
        ran = []

        class Slow:
            stop, spent, key = None, 0.0, None

            def __init__(self, *_):
                pass

            def run(self, name, with_it, turn):
                if self.stop:
                    return None
                ran.append(turn)
                started.set()
                go_on.wait(1)
                return run(with_it, turn)

            def close(self):
                ran.append("closed")

        started, go_on = threading.Event(), threading.Event()
        wait, calls = prove.concurrent.futures.wait, []

        def interrupted_once(*args, **more):
            calls.append(1)
            if len(calls) == 1:
                started.wait(5)
                raise KeyboardInterrupt
            go_on.set()
            return wait(*args, **more)

        with (tempfile.TemporaryDirectory() as folder, mock.patch.object(prove, "Bench", Slow), mock.patch("builtins.print"),
              mock.patch.object(prove.concurrent.futures, "wait", interrupted_once)):
            record = pathlib.Path(folder) / "runs.jsonl"
            args = argparse.Namespace(lanes=1, simulated=True)
            prove.play(args, [RECIPE], {}, [(RECIPE["name"], True, turn) for turn in range(3)], record)
            self.assertEqual(len(record.read_text(encoding="utf-8").splitlines()), 1)
        self.assertEqual(ran, [0, "closed"])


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
        for name in names:
            with self.subTest(name):
                task = tasks[name]
                # A key with a mistake would be a check that nobody does.
                self.assertLessEqual(set(task), prove.OF_A_TASK)
                self.assertTrue(task["check"])
                for check in task["check"]:
                    self.assertTrue(set(check) and set(check) <= prove.OF_A_CHECK, check)
                for turn in range(len(task["say"])):
                    self.assertNotRegex(json.dumps(prove.asked(task, turn)[1]), r"\{[a-z]+\}")
                self.assertGreaterEqual(len({say["in"] for say in task["say"]}), 3)
                for file in task.get("replicas", {}).values():
                    self.assertTrue((prove.REPLICAS / file).is_file(), file)

    def test_the_files_are_written_as_the_program_writes_them(self):
        for path in (prove.CATALOG, prove.PENDING):
            self.assertEqual(path.read_text(encoding="utf-8"), prove.written(prove.load(path)), path.name)


if __name__ == "__main__":
    unittest.main()
