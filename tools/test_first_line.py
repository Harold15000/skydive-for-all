"""Tests of what decides the first line of the instructions, without the app or OpenAI:

    python3 tools/test_first_line.py
"""

import contextlib
import http.client
import http.server
import io
import json
import os
import pathlib
import signal
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

sys.dont_write_bytecode = True
import first_line  # noqa: E402

SOURCE = """fn edition(os: Os) -> Option<u32> {
    match os {
        Os::Mac if is_phone() => Some(34),
        Os::Windows => None,
        Os::Linux => Some(12),
        Os::Mac => None,
    }
}

fn other(os: Os) -> Option<u32> {
    match os {
        Os::Windows => None,
        Os::Linux => None,
        Os::Mac => None,
    }
}
"""


class Server(http.server.BaseHTTPRequestHandler):
    """As OpenAI, but it takes what `waits` says for the first line of each request."""

    protocol_version = "HTTP/1.1"
    waits, seen, status, says = {}, [], 200, "click 250 130\ndone"
    #: What it refuses with, and which of the answers to a first line are wrong.
    refusal, mistakes = "no more today", {}
    #: How many tokens each answer has, if the request does not ask for fewer, and whether it is cut half way or does not end.
    written, is_cut, is_endless = 10, False, False

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        line = body["input"][0]["content"][0]["text"].split("\n")[0]
        self.seen.append(line)
        if self.status != 200:
            self.answer(self.status, json.dumps({"error": {"message": self.refusal, "code": "not_today"}}).encode())
            return
        if self.is_endless:
            self.goes_on()
            return
        time.sleep(self.waits.get(line, 0.08))
        says = "answer What button?" if self.seen.count(line) in self.mistakes.get(line, ()) else self.says
        written = min(self.written, body.get("max_output_tokens", self.written))
        usage = {"input_tokens": 3100, "output_tokens": written, "input_tokens_details": {"cached_tokens": 3000, "cache_write_tokens": 0}}
        events = [{"type": "response.created"}, {"type": "response.output_text.delta", "delta": says},
                  {"type": "response.completed", "response": {"usage": usage}}]
        self.answer(200, "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode())

    def goes_on(self):
        """For as long as somebody reads it, up to 20,000 events."""
        self.close_connection = True
        self.send_response(200)
        self.end_headers()
        with contextlib.suppress(OSError):
            for _ in range(20_000):
                self.wfile.write(b'data: {"type": "response.unheard_of.delta", "delta": "x"}\n\n')

    def answer(self, status, data):
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.is_cut:
            self.close_connection = True
            data = data[: len(data) // 2]
        self.wfile.write(data)

    def log_message(self, *_):
        pass


class Choice(unittest.TestCase):
    def test_the_quickest_one_that_stays_so(self):
        times = {None: [0.60] * 8, 5: [0.45] * 8, 6: [0.90] * 8}
        self.assertEqual(first_line.choice(times, None), 5)

    def test_one_that_was_quick_only_for_a_while_is_no_better(self):
        times = {None: [0.60] * 8, 5: [0.30] * 4 + [0.65] * 4}
        self.assertIsNone(first_line.choice(times, None))

    def test_what_there_is_stays_if_the_other_wins_by_nothing(self):
        self.assertEqual(first_line.choice({7: [0.60] * 8, 5: [0.58] * 8}, 7), 7)


class Source(unittest.TestCase):
    def test_the_number_of_each_system(self):
        self.assertEqual(first_line.numbers_in(SOURCE), {"windows": None, "linux": 12, "macos": None, "phone": 34})

    def test_it_goes_in_its_place_and_nothing_else_changes(self):
        after = first_line.put(SOURCE, {"windows": 8020, "linux": None})
        self.assertEqual(first_line.numbers_in(after), {"windows": 8020, "linux": None, "macos": None, "phone": 34})
        self.assertEqual(after.split("fn other")[1], SOURCE.split("fn other")[1])
        self.assertEqual(after.replace("Some(8020)", "None").replace("Os::Linux => None", "Os::Linux => Some(12)", 1), SOURCE)

    def test_the_one_of_the_repository_can_be_read(self):
        self.assertEqual(set(first_line.numbers_in(first_line.PROMPT.read_text(encoding="utf-8"))), set(first_line.SYSTEMS))

    def test_a_phone_and_the_mac_do_not_take_the_place_of_each_other(self):
        for system, other in [("phone", "macos"), ("macos", "phone")]:
            after = first_line.numbers_in(first_line.put(SOURCE, {system: 77}))
            self.assertEqual((after[system], after[other]), (77, first_line.numbers_in(SOURCE)[other]))


class Whole(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.prompt = pathlib.Path(folder.name) / "prompt.rs"
        self.prompt.write_text(SOURCE, encoding="utf-8")
        self.key = pathlib.Path(folder.name) / "key.txt"
        self.key.write_text("sk-test\n", encoding="utf-8")
        Server.waits, Server.seen, Server.status, Server.says = {}, [], 200, "click 250 130\ndone"
        Server.refusal, Server.mistakes = "no more today", {}
        Server.written, Server.is_cut, Server.is_endless = 10, False, False

    def connect(self):
        return http.client.HTTPConnection("127.0.0.1", self.server.server_port, timeout=10)

    def run_it(self, *more):
        """What it returns and what it says."""
        def text_of(_app, system):
            number = first_line.numbers_in(SOURCE)[system]
            return (f"Edition {number}.\n" if number else "") + f"You operate {system}\nand more"

        out = io.StringIO()
        with (mock.patch.object(first_line, "connect", self.connect), mock.patch.object(first_line, "text_of", text_of),
              mock.patch.object(first_line, "PROMPT", self.prompt), contextlib.redirect_stdout(out)):
            code = first_line.main(["--app", "app", "--key-file", str(self.key), "--rounds", "4", *more])
        return code, out.getvalue()

    def test_it_writes_the_quick_one_of_each_system(self):
        Server.waits = {"Edition 501.": 0.001, "Edition 12.": 0.001}
        code, said = self.run_it("--numbers", "501,502", "--write")
        self.assertEqual(code, 0, said)
        # The one that Linux had is as quick as the new one.
        numbers = {"windows": 501, "linux": 12, "macos": 501, "phone": 501}
        self.assertEqual(first_line.numbers_in(self.prompt.read_text()), numbers, said)
        # The first line that there was is not kept under the new one.
        self.assertNotIn("Edition 12.", [line for line in Server.seen if line.startswith("You")])
        self.assertIn("USD", said)

    def test_without_write_it_only_says_it(self):
        Server.waits = {"Edition 501.": 0.001}
        code, said = self.run_it("--numbers", "501", "--systems", "windows")
        self.assertEqual((code, self.prompt.read_text()), (0, SOURCE))
        self.assertIn("Os::Windows => Some(501)", said)

    def test_a_line_that_confuses_the_model_is_out(self):
        Server.waits, Server.says = {"Edition 501.": 0.001}, "answer What button?"
        code, said = self.run_it("--numbers", "501", "--systems", "windows", "--write")
        self.assertEqual((code, self.prompt.read_text()), (1, SOURCE), said)

    def test_a_line_with_more_mistakes_than_the_one_there_is_is_out(self):
        for wrong in [range(100), {3, 6}, {4}]:
            Server.waits, Server.seen, Server.mistakes = {"Edition 501.": 0.001}, [], {"Edition 501.": wrong}
            code, said = self.run_it("--rounds", "8", "--numbers", "501", "--systems", "windows", "--write")
            self.assertEqual((code, self.prompt.read_text()), (0, SOURCE), said)
        # With as many as the other, it can win.
        Server.seen, Server.mistakes = [], {"Edition 501.": {4}, "You operate windows": {2}}
        code, said = self.run_it("--rounds", "8", "--numbers", "501", "--systems", "windows", "--write")
        self.assertEqual((code, first_line.numbers_in(self.prompt.read_text())["windows"]), (0, 501), said)

    def test_it_stops_at_the_first_refusal(self):
        Server.status = 429
        code, said = self.run_it("--numbers", "501,502,503", "--write")
        self.assertEqual((code, self.prompt.read_text()), (1, SOURCE), said)
        self.assertLessEqual(len(Server.seen), len(first_line.SYSTEMS))
        self.assertIn("429 not_today", said)

    def test_what_openai_says_of_a_wrong_key_is_not_shown(self):
        # It quotes how it begins and how it ends.
        Server.status, Server.refusal = 401, "Incorrect API key provided: sk-proj-********WXYZ. You can find your API key at x."
        code, said = self.run_it("--numbers", "501")
        self.assertEqual(code, 1)
        self.assertIn("401", said)
        self.assertNotRegex(said, "sk-|WXYZ")

    def test_the_key_is_never_shown(self):
        for written in ["sk-test\nanother line\n", "sk-test another", "sk-tést", "\n"]:
            self.key.write_text(written, encoding="utf-8")
            code, said = self.run_it("--numbers", "501", "--write")
            self.assertEqual((code, Server.seen), (1, []), said)
            self.assertNotIn("sk-", said)

    def test_ctrl_c_stops_the_spending(self):
        threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT)).start()
        with self.assertRaises(KeyboardInterrupt):
            self.run_it("--numbers", "501,502,503,504")
        # It was going to make 100, four at a time.
        self.assertLess(len(Server.seen), 30)

    def test_it_does_not_spend_more_than_it_may(self):
        # Each request to this server costs 0.0006 USD, and there are 80 to make.
        code, said = self.run_it("--numbers", "501,502,503", "--budget", "0.02", "--write")
        self.assertEqual((code, self.prompt.read_text()), (1, SOURCE), said)
        self.assertGreater(len(Server.seen), 3)
        self.assertLessEqual(len(Server.seen) * 0.0006, 0.02)
        self.assertIn("0.02 USD that it may spend", said)

    def test_long_answers_do_not_go_over_what_it_may_spend(self):
        # The model writes, or thinks, much more than what is held for an answer.
        Server.written = 5000
        code, said = self.run_it("--numbers", "501,502,503", "--budget", "0.02")
        self.assertLessEqual(float(said.split(" USD spent")[0].split()[-1]), 0.02, said)

    def test_what_nobody_knows_the_cost_of_counts_as_all_that_it_could_cost(self):
        text = "You operate windows\nand more"
        for is_cut, status, spent in [(True, 200, first_line.most_of(text)), (False, 429, 0)]:
            Server.is_cut, Server.status, purse = is_cut, status, first_line.Purse(1)
            with mock.patch.object(first_line, "connect", self.connect), self.assertRaises(first_line.Stop):
                first_line.measure("sk-test", text, [None], 4, purse)
            self.assertEqual((purse.spent, purse.held), (spent, 0), f"cut: {is_cut}, status {status}")

    def test_an_answer_that_does_not_end_is_left(self):
        Server.is_endless, text, purse = True, "You operate windows\nand more", first_line.Purse(1)
        with mock.patch.object(first_line, "connect", self.connect), self.assertRaisesRegex(first_line.Stop, "did not end"):
            first_line.measure("sk-test", text, [None], 4, purse)
        self.assertEqual((purse.spent, purse.held, len(Server.seen)), (first_line.most_of(text), 0, 1))

    def test_without_a_connection_nothing_is_spent(self):
        self.server.shutdown()
        self.server.server_close()
        purse = first_line.Purse(1)
        with mock.patch.object(first_line, "connect", self.connect), self.assertRaises(first_line.Stop):
            first_line.measure("sk-test", "You operate windows", [None], 4, purse)
        self.assertEqual((purse.spent, purse.held), (0, 0))


if __name__ == "__main__":
    unittest.main()
