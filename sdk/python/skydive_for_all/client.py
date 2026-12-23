"""Direct requests to the local desktop app."""

import codecs
import json
import os
import stat
import sys
from http.client import HTTPConnection, HTTPException, HTTPResponse
from pathlib import Path
from typing import Any


_DEFAULT_PORT = 47613
_MAX_CONFIG = 1024 * 1024
_MAX_TOKEN = 4096
_MAX_BODY = 64 * 1024
_MAX_REPLY = 1024 * 1024


class SkydiveError(Exception):
    """The local app could not be contacted or did not return a valid success."""

    def __init__(self, message: str, *, status: int | None = None):
        super().__init__(message)
        self.status = status


class SkydiveTimeout(SkydiveError):
    """The task may still run. An app wait timeout supplies the previous run cursor."""

    def __init__(self, *, after: int | None = None):
        super().__init__(
            "Timed out. A submitted task may still run; check status before retrying.",
            status=504 if after is not None else None,
        )
        self.after = after


def _default_dir() -> Path:
    if sys.platform == "win32":
        base = os.environ.get("LOCALAPPDATA")
        if base:
            return Path(base) / "Programs" / "Skydive for All" / "data"
    else:
        base = os.environ.get("XDG_DATA_HOME")
        if base:
            return Path(base) / "skydive-for-all"
        home = os.environ.get("HOME")
        if home:
            return Path(home) / ".local" / "share" / "skydive-for-all"
    raise SkydiveError("Cannot locate the app data directory; pass data_dir explicitly.")


def _check_seconds(name: str, value: float) -> None:
    if type(value) not in (int, float) or not 0 < value <= 600:
        raise ValueError(f"{name} must be a positive number of seconds no greater than 600")


def _valid_port(port: int) -> bool:
    return type(port) is int and 1 <= port <= 65535 and port != 8765


def _read_file(path: Path, limit: int) -> bytes:
    if not stat.S_ISREG(path.stat().st_mode):
        raise SkydiveError("Expected a regular file in the app data directory.")
    with path.open("rb") as source:
        raw = source.read(limit + 1)
    if len(raw) > limit:
        raise SkydiveError("A file in the app data directory exceeds the size limit.")
    return raw


def _token(data_dir: Path) -> str:
    try:
        token = _read_file(data_dir / "token", _MAX_TOKEN).decode("ascii").strip()
    except (OSError, ValueError):
        raise SkydiveError("Cannot read the local token. Start the app and check data_dir.") from None
    if len(token) < 32 or not token.isprintable() or " " in token:
        raise SkydiveError("Invalid local token file.")
    return token


def _config_text(raw: bytes) -> str:
    # UTF-8, or what editors on Windows can save instead: UTF-16, or one byte per letter.
    if raw[:2] in (codecs.BOM_UTF16_LE, codecs.BOM_UTF16_BE):
        return raw.decode("utf-16", "replace")
    try:
        return raw.decode("utf-8-sig")
    except UnicodeDecodeError:
        return raw.decode("latin-1")


def _configured_port(data_dir: Path) -> int:
    # The app writes this file while it is open: it is not always at the port of its settings.
    try:
        other = int(_read_file(data_dir / "port", _MAX_TOKEN).decode("ascii"))
        if _valid_port(other):
            return other
    except (OSError, ValueError):
        pass

    try:
        text = _config_text(_read_file(data_dir / "skydive-for-all.conf", _MAX_CONFIG))
    except FileNotFoundError:
        return _DEFAULT_PORT
    except OSError:
        raise SkydiveError("Cannot read the app configuration.") from None

    # The app keeps the last valid port. Its 'api_url' setting is not the local API.
    port = _DEFAULT_PORT
    for line in text.split("\n"):
        key, _, value = line.partition("#")[0].partition("=")
        if key.strip().lower() == "port":
            value = value.strip().removeprefix("+").lstrip("0")
            if len(value) <= 5 and value.isascii() and value.isdecimal() and _valid_port(int(value)):
                port = int(value)
    return port


def _unique_keys(items: list[tuple[str, Any]]) -> dict[str, Any]:
    obj = dict(items)
    if len(obj) != len(items):
        raise ValueError("Duplicate JSON key")
    return obj


def _invalid_number(value: str) -> None:
    raise ValueError("Non-finite JSON number")


def _read_json(response: HTTPResponse) -> dict[str, Any]:
    try:
        if response.headers.get_content_type() != "application/json":
            raise ValueError
        size = response.getheader("Content-Length")
        if size is not None:
            if response.chunked or not size.isdecimal() or int(size) > _MAX_REPLY:
                raise ValueError
        raw = response.read(_MAX_REPLY + 1)
        if len(raw) > _MAX_REPLY or (size is not None and len(raw) != int(size)):
            raise ValueError
        data = json.loads(raw.decode("utf-8"), object_pairs_hook=_unique_keys, parse_constant=_invalid_number)
        if not isinstance(data, dict):
            raise ValueError
        return data
    except (ValueError, RecursionError, HTTPException):
        raise SkydiveError("Invalid or oversized JSON response from the app.", status=response.status) from None


def _is_run(value: object) -> bool:
    return type(value) is int and 0 <= value < 2**64


def _valid_response(data: dict[str, Any], field: str | None) -> bool:
    if data.get("ok") is not True:
        return False
    if field is None:
        return True
    value = data.get(field)
    if field == "state":
        return isinstance(value, dict)
    if field == "screens":
        return isinstance(value, list) and all(isinstance(screen, dict) for screen in value)
    if field == "after":
        return _is_run(value)
    return (
        isinstance(value, dict)
        and _is_run(value.get("run"))
        and isinstance(value.get("end"), str)
        and bool(value["end"])
    )


class Skydive:
    """Use the token file belonging to a running instance of Skydive for All."""

    def __init__(
        self, *, data_dir: str | Path | None = None, port: int | None = None, timeout: float = 10
    ):
        _check_seconds("timeout", timeout)
        self._timeout = timeout
        if port is not None and not _valid_port(port):
            raise ValueError("port must be an integer from 1 to 65535, excluding 8765")
        self._data_dir = _default_dir() if data_dir is None else Path(data_dir)
        self._port = port

    def status(self) -> dict[str, Any]:
        """Read the app state without submitting a task."""
        return self._request("GET", "/status", field="state")

    def screens(self) -> dict[str, Any]:
        """List the monitors: their id, where they are and whether the app may see them."""
        return self._request("GET", "/screens", field="screens")

    def task(self, text: str, *, wait: bool = False, max_s: float = 120) -> dict[str, Any]:
        """Submit once. By default, return the acceptance response, not a result."""
        if not isinstance(text, str) or not text.strip():
            raise ValueError("text must be a non-empty string")
        if type(wait) is not bool:
            raise ValueError("wait must be a boolean")
        _check_seconds("max_s", max_s)
        if len(text) > _MAX_BODY:
            raise ValueError("Task exceeds 64 KiB.")
        payload = {"text": text, "wait": wait, "max_s": max_s}
        try:
            body = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        except UnicodeEncodeError:
            raise ValueError("text must be valid UTF-8") from None
        if len(body) > _MAX_BODY:
            raise ValueError("Encoded task exceeds 64 KiB.")
        if wait:
            return self._request("POST", "/task", body, field="result", wait_s=max_s)
        return self._request("POST", "/task", body, field="after")

    def result(self, after: int, *, max_s: float = 120) -> dict[str, Any]:
        """Wait for the first available run newer than the supplied cursor."""
        if not _is_run(after):
            raise ValueError("after must be an unsigned 64-bit integer")
        _check_seconds("max_s", max_s)
        path = f"/result?after={after}&max_s={max_s}"
        data = self._request("GET", path, field="result", wait_s=max_s)
        if data["result"]["run"] <= after:
            raise SkydiveError("The result is not newer than the cursor.", status=200)
        return data

    def stop(self) -> dict[str, Any]:
        """Ask the app to stop the current task."""
        return self._request("POST", "/stop")

    def pause(self) -> dict[str, Any]:
        """Put the app on hold: it does not listen, look or spend until resume(). Returns when nothing listens any more."""
        return self._request("POST", "/pause")

    def resume(self) -> dict[str, Any]:
        """End the pause. Without one, go on with the task that was interrupted."""
        return self._request("POST", "/resume")

    def open_panel(self) -> dict[str, Any]:
        """Open the settings of the app on the screen of the user."""
        return self._request("POST", "/show-panel", accepted=True)

    def _request(
        self,
        method: str,
        path: str,
        body: bytes | None = None,
        *,
        field: str | None = None,
        wait_s: float = 0,
        accepted: bool = False,
    ) -> dict[str, Any]:
        # Both change when the app starts again. It writes the port first, so a new token never goes to the old port.
        token = _token(self._data_dir)
        port = _configured_port(self._data_dir) if self._port is None else self._port
        headers = {
            "Content-Type": "application/json",
            "Host": f"127.0.0.1:{port}",
            "Authorization": f"Bearer {token}",
            "Connection": "close",
        }
        connection = HTTPConnection("127.0.0.1", port, timeout=min(2, self._timeout))
        connection.set_debuglevel(0)
        try:
            connection.connect()
            connection.sock.settimeout(self._timeout + wait_s)
            connection.request(method, path, body=body, headers=headers)
            with connection.getresponse() as response:
                status = response.status
                expected = 202 if accepted or field == "after" else 200
                if status == 504 and wait_s:
                    error = _read_json(response)
                    after = error.get("after")
                    if error.get("ok") is False and error.get("error") == "timeout" and _is_run(after):
                        raise SkydiveTimeout(after=after)
                if status != expected:
                    raise SkydiveError(f"Unexpected HTTP status {status} from the app.", status=status)
                data = _read_json(response)
                if not _valid_response(data, field):
                    raise SkydiveError("The app did not return a valid success response.", status=status)
                return data
        except TimeoutError:
            raise SkydiveTimeout() from None
        except (OSError, HTTPException):
            raise SkydiveError("Local connection failed. Check the app state before retrying.") from None
        finally:
            connection.close()
