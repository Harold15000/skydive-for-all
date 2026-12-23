"""Contract tests against an isolated, single-purpose HTTP server."""

import io
import json
import runpy
import secrets
import socket
import tempfile
import threading
import unittest
from contextlib import redirect_stdout
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch

from skydive_for_all import Skydive, SkydiveError, SkydiveTimeout


class LocalServerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.data = Path(temp.name)
        self.token = secrets.token_hex(24)
        (self.data / "token").write_bytes((self.token + "\n").encode())
        self.requests = []
        self.reply = (200, {"ok": True, "state": {"active": False}})
        case = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                case.requests.append((self.command, self.path, body))
                case.authenticated = self.headers.get("Authorization") == "Bearer " + case.token
                case.host = self.headers.get("Host")
                case.origin = self.headers.get("Origin")
                case.content_type = self.headers.get_content_type()
                if hasattr(case, "block"):
                    case.block.wait(timeout=1)
                    return
                if hasattr(case, "raw_response"):
                    try:
                        self.wfile.write(case.raw_response)
                    except ConnectionError:
                        pass  # The client may close on an invalid header.
                    return
                status, payload = case.reply
                raw = json.dumps(payload).encode()
                self.send_response(status)
                if 300 <= status < 400:
                    self.send_header("Location", f"http://127.0.0.1:{case.port}/redirect")
                self.send_header("Content-Type", "application/json; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            do_POST = do_GET

            def log_message(self, *args):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.addCleanup(server.server_close)
        thread = threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        self.port = server.server_port
        self.client = Skydive(data_dir=self.data, port=self.port)

        # A regression in discovery must not let a test reach an installed app.
        connect = socket.socket.connect

        def isolated_connect(sock, address):
            if address != server.server_address:
                raise AssertionError("Only the test server may receive connections")
            return connect(sock, address)

        guard = patch.object(socket.socket, "connect", isolated_connect)
        guard.start()
        self.addCleanup(guard.stop)

    def test_status_uses_direct_authenticated_http(self):
        with patch.dict("os.environ", {"http_proxy": "http://127.0.0.1:1", "no_proxy": ""}):
            self.assertEqual(self.client.status(), self.reply[1])
        self.assertEqual(self.requests, [("GET", "/status", b"")])
        self.assertTrue(self.authenticated)
        self.assertEqual(self.host, f"127.0.0.1:{self.port}")
        self.assertIsNone(self.origin)

    def test_default_discovery_uses_the_app_port_not_a_url(self):
        data = self.data / "skydive-for-all"
        data.mkdir()
        (self.data / "token").rename(data / "token")
        (data / "skydive-for-all.conf").write_text(
            f"api_url = http://127.0.0.1:1\n# port = 2\n PORT = {self.port} # custom\n"
            "port = 8765\nport = 0\nport = bad\n",
            encoding="utf-8",
        )
        with patch("sys.platform", "linux"), patch.dict("os.environ", {"XDG_DATA_HOME": str(self.data)}):
            self.assertEqual(Skydive().status(), self.reply[1])
        self.assertTrue(self.authenticated)

    def test_the_port_in_use_wins_over_the_configured_one(self):
        settings, in_use = self.data / "skydive-for-all.conf", self.data / "port"
        settings.write_text(f"port = {self.port}\n", encoding="utf-8")
        for text in ("", "bad", "0", "8765", "70000"):
            in_use.write_text(text, encoding="utf-8")
            with self.subTest(text=text):
                self.assertEqual(Skydive(data_dir=self.data).status(), self.reply[1])
        settings.write_text("port = 1\n", encoding="utf-8")
        in_use.write_text(f"{self.port}\n", encoding="utf-8")
        self.assertEqual(Skydive(data_dir=self.data).status(), self.reply[1])

    def test_the_same_client_finds_an_app_that_started_again(self):
        (self.data / "skydive-for-all.conf").write_text("port = 1\n", encoding="utf-8")
        client = Skydive(data_dir=self.data)
        for _ in range(2):
            self.token = secrets.token_hex(24)
            (self.data / "token").write_text(self.token, encoding="ascii")
            (self.data / "port").write_text(str(self.port), encoding="ascii")
            self.assertEqual(client.status(), self.reply[1])
            self.assertTrue(self.authenticated)
        read = []
        with patch("skydive_for_all.client._read_file", side_effect=lambda path, limit: read.append(path.name) or path.read_bytes()):
            client.status()
        self.assertEqual(read, ["token", "port"])

    def test_a_configuration_saved_by_any_editor(self):
        text = f"port = {self.port}\nwords = Íñigo “Pixel”\n"
        utf16 = text.encode("utf-16-be")
        for raw in (text.encode("utf-8-sig"), text.encode("cp1252"), text.encode("utf-16"), b"\xfe\xff" + utf16):
            (self.data / "skydive-for-all.conf").write_bytes(raw)
            with self.subTest(start=raw[:4]):
                self.assertEqual(Skydive(data_dir=self.data).status(), self.reply[1])

    def test_default_windows_installation(self):
        data = self.data / "Programs" / "Skydive for All" / "data"
        data.mkdir(parents=True)
        (self.data / "token").rename(data / "token")
        with patch("sys.platform", "win32"), patch.dict("os.environ", {"LOCALAPPDATA": str(self.data)}):
            self.assertEqual(Skydive(port=self.port).status(), self.reply[1])
        self.assertTrue(self.authenticated)

    def test_invalid_port_cannot_change_the_destination(self):
        for port in (True, 0, -1, 8765, 65536, 1.5, "80", "127.0.0.1:80"):
            with self.subTest(port=port), self.assertRaises(ValueError):
                Skydive(data_dir=self.data, port=port)
        self.assertEqual(self.requests, [])

    def test_config_size_is_bounded(self):
        (self.data / "skydive-for-all.conf").write_bytes(b"#" * (1024 * 1024 + 1))
        with self.assertRaises(SkydiveError):
            Skydive(data_dir=self.data).status()
        self.assertEqual(self.requests, [])

    def test_token_file_is_required_even_after_a_successful_call(self):
        self.client.status()
        (self.data / "token").unlink()
        with self.assertRaises(SkydiveError):
            self.client.status()
        self.assertEqual(len(self.requests), 1)

    def test_token_file_is_bounded_and_header_safe(self):
        for invalid in (b"", b"x" * 31, b"x" * 4097, b"x" * 32 + b"\r\nX: y", b"\xff" * 48):
            (self.data / "token").write_bytes(invalid)
            with self.subTest(length=len(invalid)), self.assertRaises(SkydiveError):
                self.client.status()
        self.assertEqual(self.requests, [])

    def test_the_monitors_are_listed(self):
        one = {"id": "DP-1", "name": "Dell", "place": "left", "x": -1920, "y": 0, "width": 1920, "height": 1080,
               "scale": 1.0, "pointer": True, "seen": True}
        self.reply = (200, {"ok": True, "screens": [one]})
        self.assertEqual(self.client.screens(), self.reply[1])
        self.assertEqual(self.requests, [("GET", "/screens", b"")])
        self.assertTrue(self.authenticated)
        for bad in (None, {}, "DP-1"):
            self.reply = (200, {"ok": True, "screens": bad})
            with self.subTest(bad=bad), self.assertRaises(SkydiveError):
                self.client.screens()

    def test_submit_returns_the_previous_run_without_waiting(self):
        self.reply = (202, {"ok": True, "after": 7})
        text = 'Read "café".\n☕'
        self.assertEqual(self.client.task(text), self.reply[1])
        self.assertEqual(len(self.requests), 1)
        method, path, body = self.requests[0]
        self.assertEqual((method, path), ("POST", "/task"))
        self.assertTrue(self.authenticated)
        self.assertEqual(self.content_type, "application/json")
        self.assertEqual(json.loads(body), {"text": text, "wait": False, "max_s": 120})

    def test_submit_can_wait_for_a_terminal_result(self):
        result = {"run": 8, "end": "finished_unverified"}
        self.reply = (200, {"ok": True, "result": result})
        self.assertEqual(self.client.task("read", wait=True, max_s=2.5), self.reply[1])
        self.assertEqual(len(self.requests), 1)
        self.assertEqual(json.loads(self.requests[0][2]), {"text": "read", "wait": True, "max_s": 2.5})

    def test_task_validation_rejects_bad_inputs_before_sending(self):
        for value in (None, b"bytes", 3, "", " \n\t", "\udfff"):
            with self.subTest(value=value), self.assertRaises((TypeError, ValueError)):
                self.client.task(value)
        with self.assertRaises(ValueError):
            self.client.task("read", wait=1)
        for seconds in (True, 0, -1, "1", 601, float("nan"), float("inf")):
            with self.subTest(seconds=seconds), self.assertRaises(ValueError):
                self.client.task("read", wait=True, max_s=seconds)
        self.assertEqual(len(self.requests), 0)

    def test_task_validation_limits_encoded_json_not_characters(self):
        self.reply = (202, {"ok": True, "after": 0})
        self.client.task("x")
        overhead = len(self.requests.pop()[2]) - 1
        fits = "x" * (65536 - overhead)
        self.client.task(fits)
        self.assertEqual(len(self.requests[0][2]), 65536)
        for too_big in (fits + "x", "é" * 32768, '"' * 32768):
            with self.assertRaises(ValueError):
                self.client.task(too_big)
        self.assertEqual(len(self.requests), 1)

    def test_stop_only_posts_an_empty_body_to_the_task_stop_route(self):
        self.reply = (200, {"ok": True})
        self.assertEqual(self.client.stop(), {"ok": True})
        self.assertEqual(self.requests, [("POST", "/stop", b"")])
        self.assertTrue(self.authenticated)

    def test_the_app_goes_on_hold_and_comes_back(self):
        self.reply = (200, {"ok": True})
        self.assertEqual(self.client.pause(), {"ok": True})
        self.assertEqual(self.client.resume(), {"ok": True})
        self.reply = (202, {"ok": True})
        self.assertEqual(self.client.open_panel(), {"ok": True})
        self.assertEqual(self.requests, [("POST", "/pause", b""), ("POST", "/resume", b""), ("POST", "/show-panel", b"")])
        self.assertTrue(self.authenticated)
        self.reply = (409, {"ok": False, "error": "paused", "message": "On hold"})
        with self.assertRaises(SkydiveError) as caught:
            self.client.task("read")
        self.assertEqual(caught.exception.status, 409)
        # It still listens: that is not a pause.
        self.reply = (504, {"ok": False, "error": "timeout", "message": "It takes longer than usual"})
        with self.assertRaises(SkydiveError) as caught:
            self.client.pause()
        self.assertEqual((type(caught.exception), caught.exception.status), (SkydiveError, 504))

    def test_api_error_does_not_expose_credentials_or_server_details(self):
        for status in (200, 401, 403, 500):
            with self.subTest(status=status):
                self.reply = (status, {"ok": False, "error": "token", "message": self.token})
                with self.assertRaises(SkydiveError) as caught:
                    self.client.status()
                self.assertEqual(caught.exception.status, status)
                self.assertFalse(self.token in repr(caught.exception))
                self.assertFalse(self.token in repr(self.client))

    def test_api_rejects_redirect_without_replaying_the_post(self):
        for status in (301, 302, 303, 307, 308):
            with self.subTest(status=status):
                self.requests.clear()
                self.reply = (status, {"ok": True, "after": 1})
                with self.assertRaises(SkydiveError) as caught:
                    self.client.task("read")
                self.assertEqual(caught.exception.status, status)
                self.assertEqual(len(self.requests), 1)
                self.assertEqual(self.requests[0][1], "/task")

    def test_api_rejects_unexpected_success_payloads(self):
        for reply in ([], None, {"ok": 1, "state": {}}, {"ok": True}, {"ok": True, "state": []}):
            self.reply = (200, reply)
            with self.subTest(reply=reply), self.assertRaises(SkydiveError):
                self.client.status()
        for status, after in ((200, 1), (202, -1), (202, True), (202, 2**64), (202, None)):
            self.reply = (status, {"ok": True, "after": after})
            with self.subTest(status=status, after=after), self.assertRaises(SkydiveError):
                self.client.task("read")
        for value in (None, {}, {"run": 1}, {"end": "finished", "run": False}):
            self.reply = (200, {"ok": True, "result": value})
            with self.subTest(value=value), self.assertRaises(SkydiveError):
                self.client.task("read", wait=True)

    def test_wire_rejects_malformed_or_truncated_json(self):
        start = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
        good = b'{"ok":true,"state":{}}'
        for raw in (
            start + b"\r\n" + b"{",
            start + b"\r\n" + b"\xff",
            start + b"\r\n" + b'{"ok":false,"ok":true,"state":{}}',
            start + b"\r\n" + b'{"ok":true,"state":{"n":NaN}}',
            start + b"Content-Length: 100\r\n\r\n" + good,
            start + b"Content-Length: invalid\r\n\r\n" + good,
            start.replace(b"application/json", b"text/html") + b"\r\n" + good,
        ):
            self.raw_response = raw
            with self.subTest(raw=raw), self.assertRaises(SkydiveError):
                self.client.status()

    def test_wire_limits_both_fixed_and_chunked_bodies(self):
        start = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
        payload = b'{"ok":true,"state":{}}'
        for size in (1024 * 1024, 1024 * 1024 + 1):
            raw = payload.ljust(size)
            replies = [
                start + f"Content-Length: {size}\r\n\r\n".encode() + raw,
                start + f"Transfer-Encoding: chunked\r\n\r\n{size:x}\r\n".encode() + raw + b"\r\n0\r\n\r\n",
            ]
            for self.raw_response in replies:
                if size == 1024 * 1024:
                    self.assertEqual(self.client.status(), json.loads(payload))
                else:
                    with self.assertRaises(SkydiveError):
                        self.client.status()

    def test_timeout_must_be_finite_positive_and_bounded(self):
        for timeout in (True, 0, -1, "1", 601, float("nan"), float("inf")):
            with self.subTest(timeout=timeout), self.assertRaises(ValueError):
                Skydive(data_dir=self.data, port=self.port, timeout=timeout)

    def test_timeout_does_not_replay_a_submission(self):
        self.block = threading.Event()
        self.addCleanup(self.block.set)
        client = Skydive(data_dir=self.data, port=self.port, timeout=0.1)
        with self.assertRaises(SkydiveTimeout) as caught:
            client.task("read")
        self.assertIsNone(caught.exception.status)
        self.assertIsNone(caught.exception.after)
        self.assertEqual(len(self.requests), 1)

    def test_timeout_on_app_wait_preserves_cursor_without_replay(self):
        self.reply = (504, {"ok": False, "error": "timeout", "after": 9, "message": self.token})
        with self.assertRaises(SkydiveTimeout) as caught:
            self.client.task("read", wait=True, max_s=0.1)
        self.assertEqual(caught.exception.status, 504)
        self.assertEqual(caught.exception.after, 9)
        self.assertFalse(self.token in str(caught.exception))
        self.assertEqual(len(self.requests), 1)

    def test_timeout_or_lost_reply_is_not_a_reason_to_replay(self):
        self.raw_response = b""
        with self.assertRaises(SkydiveError):
            self.client.task("read")
        self.assertEqual(len(self.requests), 1)

    def test_result_reads_a_newer_run_instead_of_resubmitting(self):
        self.reply = (200, {"ok": True, "result": {"run": 10, "end": "failed"}})
        self.assertEqual(self.client.result(after=9, max_s=2.5), self.reply[1])
        self.assertEqual(self.requests, [("GET", "/result?after=9&max_s=2.5", b"")])
        self.assertTrue(self.authenticated)
        with self.assertRaises(SkydiveError):
            self.client.result(after=10)

    def test_result_requires_a_valid_cursor_and_wait_limit(self):
        for after in (-1, True, 2**64, 1.5, "1&extra=2"):
            with self.subTest(after=after), self.assertRaises(ValueError):
                self.client.result(after)
        with self.assertRaises(ValueError):
            self.client.result(0, max_s=601)
        self.assertEqual(self.requests, [])

    def test_example_only_checks_status_and_never_dumps_private_fields(self):
        data = self.data / "skydive-for-all"
        data.mkdir()
        (self.data / "token").rename(data / "token")
        (data / "skydive-for-all.conf").write_text(f"port={self.port}", encoding="utf-8")
        self.reply = (200, {"ok": True, "state": {"active": False, "detail": self.token}})
        script = Path(__file__).resolve().parents[1] / "examples" / "status.py"
        output = io.StringIO()
        with patch("sys.platform", "linux"), patch.dict("os.environ", {"XDG_DATA_HOME": str(self.data)}):
            with redirect_stdout(output):
                runpy.run_path(str(script), run_name="__main__")
        self.assertEqual(self.requests, [("GET", "/status", b"")])
        self.assertFalse(self.token in output.getvalue())
        self.assertIn("No active task", output.getvalue())
