# Skydive for All · Python SDK

A synchronous client for the local API of [Skydive for All](https://github.com/Harold15000/skydive-for-all). Requires Python 3.10 or later and no third-party runtime packages. The SDK does not install or launch the desktop app.

## Install and check status

From the repository root, with the desktop app running under the same user account:

```sh
python -m pip install ./sdk/python
python sdk/python/examples/status.py
```

The example makes one read-only request. It does not submit a task or print task text.

```python
from skydive_for_all import Skydive

client = Skydive()
state = client.status()["state"]
print("Task active:", state["active"])
```

## Calls

Successful calls return the JSON object of the app as a dictionary. [`docs/LOCAL-API.md`](https://github.com/Harold15000/skydive-for-all/blob/main/docs/LOCAL-API.md) describes every route and field.

| Call | Behavior |
| --- | --- |
| `client.status()` | Reads `state`, including `active`, `last_run` and `last_result`. |
| `client.screens()` | Lists `screens`, the monitors: their `id`, where they are and whether the app may see them. |
| `client.task(text)` | Submits once. HTTP 202 means accepted, **not completed**. `after` is the previous run number. |
| `client.task(text, wait=True, max_s=120)` | Submits once and waits for a newer `result`. |
| `client.result(after, max_s=120)` | Reads the first available `result` newer than `after`, without submitting anything. |
| `client.stop()` | Requests a stop for the current task. `{"ok": true}` acknowledges the request; check status for the effect. |
| `client.pause()` | Puts the app on hold: it does not listen, look or spend. Returns when nothing listens any more; if something still does after 8 seconds, it fails with HTTP 504. Tasks sent meanwhile fail with HTTP 409. |
| `client.resume()` | Ends the pause, and returns in the same way. Without one, goes on with the task that was interrupted. |
| `client.open_panel()` | Opens the settings on the screen of the user. |

**Submitting a task can operate the desktop, send screen content to a model and incur charges.** Only pass trusted instructions. Status and result dictionaries can contain private text; avoid logging them.

For an intentional submission, keep the cursor so you can wait without sending the task a second time:

```python
def submit_once(client, text):
    accepted = client.task(text)
    return client.result(accepted["after"])["result"]
```

Inspect `result["end"]` before assuming success. For example, `failed`, `stopped` and `finished_unverified` are valid terminal responses. `after` is a session-wide cursor, not a task ID. Avoid concurrent submissions or a different task may finish first.

## Configuration and limits

`Skydive(data_dir=None, port=None, timeout=10)` accepts keyword arguments only. Set `data_dir` to the directory containing the app's `token` and `skydive-for-all.conf` files for a portable or custom installation.

- On Linux and macOS, discovery uses `$XDG_DATA_HOME/skydive-for-all` or `~/.local/share/skydive-for-all`. On Windows, it uses the standard installation's `data` directory next to the executable.
- The SDK reads the port on every call: the one in the file `port`, which the app writes while it is open, or the last valid `port` setting, defaulting to `47613`. An explicit `port` overrides both. Ports must be integers from 1 through 65535, excluding the reserved port 8765.
- Requests go directly to `127.0.0.1` over HTTP. The SDK never uses a proxy, follows redirects or retries a request. Only use a trusted local app and port. The client reads the bearer token from disk on every call, since the app makes a new one each time it starts, and never writes it. Keep the token file private.
- Nonblank task text must fit in a 64 KiB UTF-8 JSON request, including escaping and other fields. The SDK caps responses and configuration files at 1 MiB each, and token files at 4 KiB.
- `timeout` and `max_s` must be positive and at most 600 seconds. The connection timeout is the smaller of `timeout` and 2 seconds. Socket operations use `timeout`, plus `max_s` for calls that wait for a result. A wait limit does not cancel the task.

## Errors and recovery

Invalid arguments raise `ValueError`. File, connection, protocol and API failures raise `SkydiveError`; its `status` is the HTTP status when available. For HTTP 401, check that the token file belongs to the running app. Exceptions do not include response bodies.

`SkydiveTimeout` is a subclass of `SkydiveError`. If the app's wait for a result expires (HTTP 504), `error.after` is the cursor: call `client.result(error.after)` to keep waiting. For a socket timeout, `error.after` is `None`. **A lost response does not imply a failed submission.** Check `client.status()` before deciding what to do. Do not automatically resubmit.

## Local verification

From `sdk/python`:

```sh
python -m unittest discover -s tests -v
python -m pip wheel --no-index --no-deps --no-build-isolation --wheel-dir dist .
```

The tests use temporary files and an isolated HTTP server on an ephemeral loopback port. They do not require the desktop app, an account or a model. The offline wheel command requires a local installation of setuptools 77 or newer.
