#!/usr/bin/env python3
"""Find a quick first line for the instructions of the model. Before a release, with its program already built:

    python3 tools/first_line.py --app target/release/skydive-for-all --key-file key.txt

What a request begins with, up to the first point of the cache, seems to decide which server of OpenAI answers it, and some
take twice as long as others. With the same text and another first line, the first command took from 0.3 to 0.8 s, and a day
later the quick lines were still the quick ones. With the same lines and another end of the text, they were not. So any change
in the instructions can make every request of the app slower, or quicker, and nobody would know why. What goes behind that
point, such as the lessons of the user, changes nothing. OpenAI shares out the requests of each organization apart: a line that
is quick with this key may not be so with the one of somebody else.

This takes the final text of each system from the program and asks the same with several first lines, in turns, so that all
of them have the same network. It says which one goes in `edition`, in src/core/prompt.rs. With --write it puts it there:
then build the program again and run its tests. The line that there is stays unless another one is clearly quicker in both
halves of the time. A line only changes where the requests go: the model is asked to do something, and a line with which it
fails more than with the one that there is, is out.

It takes about a minute and 0.30 USD. It ends with 1, and writes nothing, if OpenAI refuses a request or the money runs out.
It needs Python 3.10 or later and nothing else.
"""
import argparse
import base64
import concurrent.futures
import http.client
import json
import pathlib
import random
import re
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

ROOT = pathlib.Path(__file__).resolve().parents[1]
PROMPT = ROOT / "src/core/prompt.rs"
#: Each system, as it is in `edition`.
SYSTEMS = {"windows": "Os::Windows", "linux": "Os::Linux", "macos": "Os::Mac", "phone": "Os::Mac if is_phone()"}
MODEL = "gpt-6.1-terra"
#: USD for each token in the fast tier: new, read from the cache, written to it, and of the answer.
NEW, READ, WRITTEN, OUT = 2e-6, 0.1e-6, 2.5e-6, 10e-6
#: The tokens that an answer may have, also the ones that the model thinks: what is held for it, and what the request allows. The
#: longest of 1,071 answers of this model to the app, with this effort, had 144.
MOST_OUT = 300
#: One that does not keep to that would go on being paid. Each event brings a token, or almost.
MOST_EVENTS = 3 * MOST_OUT
#: What another line has to win to be worth the change.
LEAST_S, LEAST_SHARE = 0.02, 0.05
#: Wrong answers with a line, of all, that put it out.
WRONG = 0.25
#: The screen that the model sees, and the button on it.
WIDTH, HEIGHT = 320, 180
BUTTON = (200, 110, 300, 150)


class Stop(Exception):
    """Nothing else is asked."""


class Refused(Stop):
    """OpenAI did not take the request, so it costs nothing."""


def connect():
    return http.client.HTTPSConnection("api.openai.com", timeout=60)


def text_of(app, system):
    """What the requests of the program begin with on that system, through a file: on Windows it has no console."""
    with tempfile.TemporaryDirectory() as folder:
        out = pathlib.Path(folder) / "instructions.txt"
        subprocess.run([app, "instructions", system, str(out)], check=True, timeout=60)
        return out.read_bytes().decode("utf-8")


def first_of(number):
    return f"Edition {number}.\n" if number is not None else ""


def edition_in(source):
    """Where the function with the numbers is."""
    found = re.search(r"^fn edition\(os: Os\) -> Option<u32> \{\n.*?^\}", source, re.M | re.S)
    if not found:
        raise SystemExit("there is no `edition` in the source of the instructions")
    return found


def numbers_in(source):
    arms = dict(re.findall(r"^ +(Os::.+) => (None|Some\(\d+\)),$", edition_in(source)[0], re.M))
    return {system: None if arms[name] == "None" else int(arms[name][5:-1]) for system, name in SYSTEMS.items()}


def arm(system, number):
    return f"{SYSTEMS[system]} => {'None' if number is None else f'Some({number})'}"


def put(source, numbers):
    place = edition_in(source)
    text = place[0]
    for system, number in numbers.items():
        text = re.sub(rf"{re.escape(SYSTEMS[system])} => (None|Some\(\d+\))", arm(system, number), text)
    return source[: place.start()] + text + source[place.end():]


def picture():
    """A grey screen with a blue button."""
    left, top, right, bottom = BUTTON
    plain = b"\0" + b"\xee\xee\xee" * WIDTH
    crossed = b"\0" + b"\xee\xee\xee" * left + b"\x1f\x5f\xe0" * (right - left) + b"\xee\xee\xee" * (WIDTH - right)
    rows = b"".join(crossed if top <= y < bottom else plain for y in range(HEIGHT))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", WIDTH, HEIGHT, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


def body(text):
    """The first request of a task, as `Request::body` makes it, without the lessons."""
    image = "data:image/png;base64," + base64.b64encode(picture()).decode()
    fixed = {"type": "input_text", "text": text, "prompt_cache_breakpoint": {"mode": "explicit"}}
    return {
        "model": MODEL, "store": False, "stream": True, "service_tier": "fast", "reasoning": {"effort": "low"},
        "max_output_tokens": MOST_OUT, "prompt_cache_options": {"mode": "explicit"},
        "input": [
            {"role": "developer", "content": [fixed]},
            {"role": "user", "content": "Instruction: Click the blue button"},
            {"role": "user", "content": [
                {"type": "input_text", "text": f"Current screen, {WIDTH} x {HEIGHT} pixels:"},
                {"type": "input_image", "image_url": image, "detail": "high"},
            ]},
        ],
    }


def cost(usage):
    more = usage.get("input_tokens_details") or {}
    read, written = more.get("cached_tokens") or 0, more.get("cache_write_tokens") or 0
    return (usage["input_tokens"] - read - written) * NEW + read * READ + written * WRITTEN + usage["output_tokens"] * OUT


def most_of(text):
    """What a request with this text can cost: all of it new, a picture and a long answer. A token has some four letters."""
    return (len(text) / 3 + 500) * WRITTEN + MOST_OUT * OUT


def code_of(answer):
    """Why OpenAI refuses, in one word: what it says of a wrong key quotes a part of it."""
    try:
        error = json.loads(answer)["error"]
        found = [error.get(name) for name in ("code", "type")]
    except (ValueError, LookupError, TypeError, AttributeError):
        return ""
    return next((word for word in found if isinstance(word, str) and re.fullmatch(r"[a-z0-9_]{1,60}", word)), "")


def ask(connection, key, text):
    """How long the first command takes to arrive, whether it is the right one, and what it costs."""
    start = time.perf_counter()
    connection.request("POST", "/v1/responses", json.dumps(body(text)),
                       {"Authorization": f"Bearer {key}", "Content-Type": "application/json"})
    answer = connection.getresponse()
    if answer.status != 200:
        raise Refused(f"OpenAI answered {answer.status} {code_of(answer.read(10_000))}".strip())
    said, took, usage, events = "", None, None, 0
    for line in answer:
        if not line.startswith(b"data: {"):
            continue
        events += 1
        if events > MOST_EVENTS:
            # Leaving closes its connection, which is what stops it.
            raise Stop("an answer did not end")
        event = json.loads(line[6:])
        if event["type"] == "response.output_text.delta":
            said += event["delta"]
            if took is None and "\n" in said:
                took = time.perf_counter() - start
        elif "usage" in event.get("response", {}):
            usage = event["response"]["usage"] or usage
    if usage is None:
        raise Stop("an answer came without its end")
    return took or time.perf_counter() - start, is_right(said), cost(usage)


def is_right(said):
    found = re.match(r"\s*click (\d+)[ ,]+(\d+)", said)
    left, top, right, bottom = BUTTON
    return bool(found) and left <= int(found[1]) <= right and top <= int(found[2]) <= bottom


class Purse:
    """The money of all the systems, and whether they have to stop."""

    def __init__(self, most):
        self.most, self.spent, self.held, self.lock, self.stopped = most, 0.0, 0.0, threading.Lock(), threading.Event()

    def hold(self, usd):
        """Before a request that can cost this much: the others have asked for something too, and it is not known yet for how much."""
        if self.stopped.is_set():
            raise Stop("")
        with self.lock:
            if self.spent + self.held + usd > self.most:
                raise Stop(f"one more request can go over the {self.most} USD that it may spend")
            self.held += usd

    def pay(self, held, usd):
        with self.lock:
            self.held -= held
            self.spent += usd


def measure(key, text, lines, rounds, purse):
    """The times of each line, and which ones the model does not get along with. The first one is the one that there is."""
    times, wrong = {line: [] for line in lines}, dict.fromkeys(lines, 0)
    connection = connect()
    try:
        connection.connect()
        for turn in range(rounds + 1):
            order = list(lines)
            random.shuffle(order)
            for line in order:
                whole = first_of(line) + text
                # If it fails half way nobody says what it cost: all that it could.
                usd = most = most_of(whole)
                purse.hold(most)
                try:
                    took, right, usd = ask(connection, key, whole)
                except Refused:
                    usd = 0
                    raise
                finally:
                    purse.pay(most, usd)
                wrong[line] += not right
                # The first time, the server has to read the whole text.
                if turn:
                    times[line].append(took)
    except Stop:
        purse.stopped.set()
        raise
    except (OSError, http.client.HTTPException) as e:
        purse.stopped.set()
        raise Stop(f"OpenAI: {type(e).__name__}: {e}") from e
    finally:
        connection.close()
    return times, {line for line in lines if wrong[line] > min(WRONG * (rounds + 1), wrong[lines[0]])}


def halves(times):
    middle = len(times) // 2
    return statistics.median(times[:middle]), statistics.median(times[middle:])


def choice(times, current):
    """The quickest line, if it beats the one that there is in both halves of the time. If none does, the one there is."""
    now = halves(times[current])

    def wins(line):
        return all(a < b - max(LEAST_S, LEAST_SHARE * b) for a, b in zip(halves(times[line]), now))

    return min(filter(wins, times), key=lambda line: statistics.median(times[line]), default=current)


def table(system, times, out, chosen):
    rows = []
    for line in sorted(times, key=lambda line: statistics.median(times[line])):
        a, b = halves(times[line])
        note = "  the model does not do what it is asked" if line in out else "  <- this one" if line == chosen else ""
        rows.append(f"{system:8} {first_of(line).strip() or 'no line':14} {statistics.median(times[line]):.2f} s  "
                    f"(first half {a:.2f}, second {b:.2f}){note}")
    return "\n".join(rows)


def options(words):
    def numbers(text):
        return [int(n) for n in text.split(",") if n.strip()]

    def systems(text):
        found = [s.strip() for s in text.split(",") if s.strip()]
        if not found or set(found) - set(SYSTEMS):
            raise argparse.ArgumentTypeError(f"some of {', '.join(SYSTEMS)}")
        return found

    def rounds(text):
        if int(text) < 4:
            raise argparse.ArgumentTypeError("4 at least")
        return int(text)

    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--app", required=True, help="the program of the release, of any system: it has the text of all of them")
    p.add_argument("--key-file", required=True, type=pathlib.Path, help="a file with the key of OpenAI")
    p.add_argument("--systems", type=systems, default=list(SYSTEMS), help="windows,linux,macos,phone")
    p.add_argument("--numbers", type=numbers, help="the lines to try, instead of 5 at random")
    p.add_argument("--rounds", type=rounds, default=8, help="how many times each line counts")
    p.add_argument("--budget", type=float, default=0.5, help="the most that it can spend, in USD")
    p.add_argument("--write", action="store_true", help="put the numbers in src/core/prompt.rs")
    return p.parse_args(words)


def main(words=None):
    asked = options(words)
    key = asked.key_file.read_text(encoding="utf-8").strip()
    if not key.isascii() or len(key.split()) != 1:
        # As a header it would fail, and the error shows it.
        print("the file has to have the key of OpenAI and nothing else")
        return 1
    source = PROMPT.read_text(encoding="utf-8")
    now = numbers_in(source)
    tried = asked.numbers or random.sample(range(1000, 10000), 5)
    purse = Purse(asked.budget)
    texts = {}
    for system in asked.systems:
        text = text_of(asked.app, system)
        if not text.startswith(first_of(now[system])) or (now[system] is None and text.startswith("Edition ")):
            print(f"{system}: the program does not have the first line of the source: build it again")
            return 1
        texts[system] = text[len(first_of(now[system])):]

    def lane(system):
        return measure(key, texts[system], list(dict.fromkeys([now[system], *tried])), asked.rounds, purse)

    chosen, problems = {}, []
    with concurrent.futures.ThreadPoolExecutor(len(texts)) as pool:
        try:
            for system, lane_of in [(s, pool.submit(lane, s)) for s in texts]:
                try:
                    times, out = lane_of.result()
                except Stop as e:
                    problems.append(f"{system}: {e}" if str(e) else "")
                    continue
                if now[system] in out:
                    problems.append(f"{system}: the model does not do what it is asked with the line that there is")
                    print(table(system, times, out, None), "\n")
                    continue
                chosen[system] = choice({line: t for line, t in times.items() if line not in out}, now[system])
                print(table(system, times, out, chosen[system]), "\n")
        finally:
            # After Ctrl+C the lanes would go on to the end, and pay for it.
            purse.stopped.set()
    print(f"{purse.spent:.2f} USD spent")
    if problems:
        print("\n".join(p for p in problems if p), "\nnothing is written")
        return 1
    new = {system: number for system, number in chosen.items() if number != now[system]}
    if not new:
        print("the first lines that there are can stay")
    elif asked.write:
        PROMPT.write_text(put(source, new), encoding="utf-8", newline="\n")
        print("written:", ", ".join(arm(*pair) for pair in new.items()) + ". Now build it again and run its tests")
    else:
        print("in `edition` of src/core/prompt.rs (or with --write):", ", ".join(arm(*pair) for pair in new.items()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
