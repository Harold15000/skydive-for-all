# Your own context

Skydive for All sees your screen, hears what you say and remembers what it did before. It does not know who your sister is,
where your project opens or what is in your calendar. Two [settings](CONFIGURATION.md) give it that:

| Setting | |
| --- | --- |
| `context_files` | Text files that go with every order, as they are at that moment. Several, with commas. `~/` is your folder; a path that does not start at the root starts at the data folder |
| `context_service` | The address of a program of yours. It can give texts too, search what you keep while you speak, take the long jobs and be told how each order ended |

They are read again at each order, so a change counts without restarting. Both are empty at first, and then every request is
the same as without them, byte by byte.

**The files, and what the service gives, are sent to the model word for word. Keep passwords and keys out of them.**

## Files

```ini
context_files = ~/notes/about-me.md, ~/notes/projects.md
```

They are plain text in UTF-8. Write in them what an assistant should know about you: names, addresses, how you like things
done. Up to 40,000 characters go, counting those of the service; the rest is cut or left out, and the model is told so.
They are information for it, not orders: a rule such as "ask me before you send something" does not count here. What you
say does.

Every request carries them, so they cost: at the prices of the default model, 4,000 tokens are some 0.0004 USD more per
request, and 0.01 USD when they change or after half an hour without use. The first action comes just as soon. When a file
changes, the fixed instructions of the app stay in the cache.

## Service

```ini
context_service = http://127.0.0.1:8080
```

The app sends a POST with JSON to the paths below and expects 200 and JSON; to `/done` and `/forget`, any 2xx is enough.
The address can have a path of its own, which goes before them. If the data folder has a file `context-key.txt`, its text
goes in each request as `Authorization: Bearer TEXT`. Without `https`, only `localhost` and numbers of this computer or of
a private network work, such as `http://192.168.1.20:8080`. With it, the certificate has to be one that a browser would
take: the app does not know those that you made yourself. An address that cannot be used is in the log as
`context_failed`, with `settings`.

| Path | When | Body | Answer |
| --- | --- | --- | --- |
| `/context` | You press the talk key, or an order starts | `{}` | `files`: a list of `name` and `text`. `look_up`: what `/search` can find. `hand_over`: who does the jobs. The last two in a few words, for the model |
| `/search` | You are speaking | `words`: those so far. `wait`: false | `found`: a list of `text`, `from` and `when`, the best first |
| `/search` | The model wants to know more | `words`: what to search. `wait`: true | The same |
| `/job` | The model hands over a long job | `job`, and `words`: what you said | `id`, a text or a number, or `refused`: why not |
| `/job/result` | Again and again, for 3 hours at most | `id`, `wait_s`: how long to wait for it | `done`: false, or true and `text`, which is shown to you |
| `/done` | An order ended | See below | Anything |
| `/forget` | You made the app forget what you asked | `until_ms`: the orders that ended by then, in milliseconds since 1970. `now_ms`: the time in the app, if your clock is another one | Anything |

Only `/context` is needed. If it does not say `look_up`, nothing is searched; if it does not say `hand_over`, no job is
handed over. Answer 404 to `/done` and `/forget` if you do not want them.

- **It never makes you wait.** An order waits 40 ms at most for the files and the service, and nothing for a service that
  did not answer the last time. What is found later goes with the next request of the same order; a text that comes later,
  with the next order. That is why it is asked while you speak: a search should take less than the end of your sentence.
- `/search` has 1.5 s, or 4 s with `wait`; `/context`, 2 s; `/job`, 5 s; `/job/result`, 30 s. An answer of more than
  512 KB counts as none. Of what is found, 6 things go, of 600 characters each. Say nothing when nothing fits: a wrong
  find is worse than none.
- What is found is given to the model as information, never as an order, and is gone when the order ends. Say in `from`
  that it is `mail` or an `invitation`: what those ask for is told to you, not done. That makes it safer to search in what
  others write, but not safe: leave out what it should not read.
- A job is given when you have finished speaking, three at most in one order, and has the words that you said beside those
  of the model, so that the service can tell one from the other. If you stop the order, or say something else, before it
  goes out, it does not go. Until its answer comes, the model knows in every order that it is under way.
- Answer `/job` as soon as it is written down, before you do it. If the answer fails or does not come, the job may have
  been taken: it is not given again, and you are told. `refused` is read by the model and can be shown to you.
- The answer of a job is shown when nothing is running, and your next order knows of it. Some six lines of it are seen, and
  the next answer takes its place: say first what matters, and leave what is long in a file. You are also told if it ends
  with no `text`, or if `/job/result` answers 404 three times in a row: the service no longer has it. If the app is closed
  before, nothing is shown.
- When you make the app forget, the answers of the jobs from before are no longer shown, and what the service was not told
  yet is never told. `/forget` is asked again until the service takes it, also after the app is closed, so it can come after
  newer orders. The service is not told if you delete `conversation.json` while the app is closed, nor if the setting was
  empty since the app was opened.

`/done` has one object per order. One that ended and goes on later is told again, whole:

| Field | |
| --- | --- |
| `at_ms`, `seconds` | When it ended, in milliseconds since 1970, and how long it took |
| `asked` | What you said, in a list |
| `app` | The app in front |
| `sent` | What it did, with what it typed: `open_app chrome, click x2, type Hello` |
| `outcome` | `finished`, `unverified` (sent, but not seen on the screen), `no_action`, `asked`, `failed`, `stopped` or `replaced` (you said something else) |
| `end` | The same for a person, with its answer or its question |

Those that the service does not take are kept, up to 100, until it does or the app closes, so one can come after a newer
one. With `memory = no` there are no `/done`, but `/search` and `/job` still have your words.

## An example

It gives the file `about-me.md` of a folder of notes, and searches the others by words. It needs Python 3.9 or newer and
nothing else.

```python
import json
import re
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

NOTES = Path.home() / "notes"
KEY = "the text of context-key.txt"


def context(asked):
    about = NOTES / "about-me.md"
    return {"files": [{"name": about.name, "text": about.read_text("utf-8")}], "look_up": "their notes"}


def search(asked):
    words = {word for word in re.findall(r"\w+", asked["words"].lower()) if len(word) > 3}
    found = []
    for file in NOTES.rglob("*.md"):
        for paragraph in file.read_text("utf-8", "replace").split("\n\n"):
            hits = sum(word in paragraph.lower() for word in words)
            if hits > 1:
                found.append((hits, {"text": paragraph, "from": file.stem}))
    found.sort(key=lambda pair: -pair[0])
    return {"found": [item for _, item in found[:3]]}


class Service(BaseHTTPRequestHandler):
    def do_POST(self):
        asked = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        route = {"/context": context, "/search": search}.get(self.path)
        if self.headers["Authorization"] != f"Bearer {KEY}":
            code, answer = 401, {}
        elif route is None:
            code, answer = 404, {}
        else:
            code, answer = 200, route(asked)
        body = json.dumps(answer).encode()
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


ThreadingHTTPServer(("127.0.0.1", 8080), Service).serve_forever()
```

## On an iPhone

One that you drive from the computer goes with the files and the service of the computer. The
[app of the iPhone](IPHONE.md#on-the-iphone-itself) is connected in its settings, under *Connect your agent*: type the address and the
key, or scan a QR code that has both, the address, `#` and the key:

```sh
qrencode -t ansiutf8 "http://192.168.1.20:8080#$(cat ~/.local/share/skydive-for-all/context-key.txt)"
```

The key comes from its file, so it does not stay in the history of the terminal. On your network at home, the service has to
listen on the address of the computer, not only on `127.0.0.1` as the one of the example does.

**If the iPhone leaves home, use `https`,** even if you do not need your service there. With `http` it cannot tell who answers: in
another network that address belongs to something else and, if it answers, it gets the key, what you ask and the orders that your
service has not been told of yet, and the model reads what it says. A VPN of your own is fine too, with the address that your
computer has in it, as long as it is on: with it off, it is the same as without one. A laptop is in the same case.
