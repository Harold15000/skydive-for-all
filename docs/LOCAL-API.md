# Local API

While it runs, Skydive for All answers HTTP on `127.0.0.1:47613`, so that your own scripts and assistants can give it tasks,
read how they ended and look after what it has learned. The command line (`skydive-for-all ctl`) and the
[Python SDK](../sdk/python/README.md) are clients of this API.

**A task sent here does the same as one said aloud: it uses your mouse and keyboard, and it costs money.** Send only
instructions you trust.

## Rules

- It listens on 127.0.0.1 only. The port is `port` in the [settings](CONFIGURATION.md) or, if another program has it, or another
  user of the computer with the app open, any other one. While the app is open, the file `port` of the data folder says which.
- Every request needs `Authorization: Bearer TOKEN`, where TOKEN is the text of the file `token` in the data folder. It is a
  new one each time the app starts: read both files for each request, the token first. Any program that can read that file can
  use your desktop through the app: keep it private.
- It refuses requests with an `Origin` header (web pages) or with a `Host` other than `127.0.0.1:PORT` or `localhost:PORT`.
- Bodies and answers are JSON. A success has `"ok": true`; an error has `"ok": false`, `error` (a fixed code) and `message`.
- Each connection is for one request, which has 10 seconds to arrive and a body of 64 KB at most.

```sh
token=$(cat ~/.local/share/skydive-for-all/token)
curl -s -H "Authorization: Bearer $token" http://127.0.0.1:47613/status
curl -s -H "Authorization: Bearer $token" http://127.0.0.1:47613/task \
     -d '{"text": "add 125 and 375 in the calculator and tell me the result", "wait": true}'
```

## Routes

| Route | Body or query | Answer |
| --- | --- | --- |
| `GET /status` | | `state`: what the capsule shows, and how the last task ended |
| `POST /task` | `text`, `wait` (false), `max_s` (120, at most 600) | Without `wait`, 202 and `after`. With it, `result`, or 504 if the task goes on |
| `GET /result` | `?after=N&max_s=S` | `result` of the first task newer than run N, or 504 |
| `POST /stop` | | Stops the task |
| `POST /pause` | | Puts the whole app on hold: it does not listen, look or spend, and the talk key is a normal key. A running task stops. The answer comes when nothing listens any more, or 504 if something still does after 8 seconds |
| `POST /resume` | | Ends the hold, and answers in the same way. Without one, goes on with the task that was interrupted |
| `POST /show-panel` | | 202. Opens the settings on the screen of the user |
| `POST /quit` | | Closes the app |
| `GET /windows` | | `windows`: title, program, rectangle and focus of the app windows |
| `GET /screens` | | [`screens`](#screens): the monitors, where they are and which ones the app may see |
| `GET /screen` | `?x=&y=&w=&h=` (optional) | A JPEG of the screen where the user is, or of that region at full resolution. Its geometry goes in the header `X-skydive-for-all-meta`: `image` is the size of what comes, also of a region. 403 if the user is on a screen that the app may not see, and 400 if the region is on one |
| `GET /marks` | | `marks`: [where each mark that came this way is now](#marks) |
| `POST /marks` | `lines`; optional `image`, `region` | [Draws on the screen](#marks), without a task or the model. `drawn`: how many. `not_drawn`: each `line` that was not, and `why` |
| `GET /lessons` | | `lessons` (text) and `length` |
| `POST /lessons` | `text` | Adds a lesson. `outcome`: `kept`, `kept_cut`, `known` or `full` |
| `PUT /lessons` | `text` | Replaces all the lessons, one per line |
| `GET /recipes` | | `memory`: `recipes`, `app_facts`, `enabled` and `catalog` (whether the ones that come with the app are used). Those have `origin: "factory"`, the figures of this computer, and an `id` that is another each time the app opens: the ids go to the log, which must not tell what was asked |
| `POST /recipe` | `when`, `steps`; optional `id`, `said`, `app`, `avoid` | Adds a recipe, or improves the one with that `id`. With the `id` of a factory one, the recipe is yours from then on and takes its place |
| `POST /recipe/delete` | `id` | A factory one never comes back, not even with a new version of the app |
| `POST /app-fact` | `app`, `text` | Sets the fact about an app; an empty text deletes it |
| `POST /memory` | `enabled` | Turns learning on or off until the app closes |
| `GET /conversation` | | `conversation`: what was asked in the last two days, what was sent, how each task ended and its notes |
| `POST /forget` | | Forgets it, and what was asked of an iPhone too, or 500 if any of it is still on the disk |

`POST /talk` and `POST /hands-free` press the talk key for a test. They work only with the `test_voice` setting, so nobody
can use them to listen to the real microphone.

While the app is on hold, `/task`, `/talk`, `/hands-free`, `/screen`, `/windows` and `/marks` answer 409 with the error
`paused`. A task that the hold stopped does not go on by itself afterwards: `POST /resume` once more to continue it.

The window of the settings is not here. It has a port of its own, another one each time the app starts, and a door of its own:
the token does not open it, and what opens it is not valid here.

## State

```json
{
  "phase": "ready", "title": "Ready", "detail": null,
  "active": false, "resumable": false, "paused": false, "hands_free": false,
  "last_run": 7, "last_result": {"run": 7, "end": "answered", "note": "500", "posted": true, "reason": null, "reason_text": null},
  "system": {"user_idle_ms": 5300}
}
```

`phase` is one of `ready`, `listening`, `thinking`, `checking`, `waiting`, `blocked`, `paused`, `asking`, `done`, `answered`,
`no_action`, `unverified`, `stopped` and `failed`. In `waiting`, a guide has marked a step and waits for the user to do it. The
phase `paused` is a task that the user interrupted; the field `paused` is the whole app on hold. `title` and `detail` are the
words of the capsule, in the language of the app: they can contain what the user said. The fields of `system` depend on the operating system.

## Screens

From left to right and from top to bottom, which is how the app numbers them.

```json
{"id": "DP-1", "name": "Dell U2720Q", "place": "left", "x": -1920, "y": 0, "width": 3840, "height": 2160, "scale": 2.0, "pointer": false, "seen": true}
```

| Field | |
| --- | --- |
| `id` | What to write in the [settings](CONFIGURATION.md#several-monitors) `screens` and `open_on`. It is the same after restarting |
| `name` | The one people know it by |
| `place` | `left`, `right`, `middle`, `top`, `bottom right`, `second from the left`… Empty if there is only one |
| `x`, `y` | Its corner on the desktop, in the same coordinates as the rectangles of the windows |
| `width`, `height` | In physical pixels. On macOS and Linux, divide them by `scale` to have its size on the desktop |
| `pointer` | The user is on it: it has the pointer or, on Linux, the focus |
| `seen` | The app may see it and act on it |

## Marks

`POST /marks` draws over the screen with the same lines that the model writes to show something. It touches nothing and costs
nothing.

```json
{"lines": ["box 420 300 180 40", "arrow 700 500 610 340", "card@steps 40 40 Steps\\n1. Open the menu"]}
```

| Field | |
| --- | --- |
| `lines` | From 1 to 60, with a command in each: `point X Y [TEXT]`, `circle X Y RADIUS`, `box X Y WIDTH HEIGHT`, `arrow X1 Y1 X2 Y2`, `highlight X Y WIDTH HEIGHT`, `callout X Y TEXT`, `card X Y TITLE\nTEXT`, `pill X Y TEXT`, `step X Y NUMBER [TEXT]`, `check X Y`, `cross X Y`, `keep_marks` and `clear_marks`. Also any figure: `line X Y X Y…`, `path X Y X Y…` (a smooth stroke), `polygon X Y X Y X Y…`, `ellipse X Y RX RY`, `text X Y TEXT`, `spotlight X Y WIDTH HEIGHT`, `zoom X Y WIDTH HEIGHT [TIMES]` and `countdown X Y SECONDS [TEXT]`. With a name (`card@steps`), the same name again changes it, `glide steps X Y X Y… time=3 repeat=yes` moves it, and `erase steps` or `strike steps` ends it |
| `image`, `region` | The image that the points are of: its size, `[width, height]`, and the part of the desktop that it shows, `[x, y, width, height]`. That part is `region` in the header of `GET /screen`, or `display` if it was a whole screen. Without them, the points are those of the screen where the user is |

Before its text, a drawing takes options: `color=` (a name or six digits), `width=` (points), `fill=yes`, `fill=soft` or
`fill=` a colour, `size=` (height of the letters), `anim=draw`, `pulse` or `march`, `time=` (seconds of the animation), `stay=`
(seconds on the screen) and `stick=page`, `screen` or `object` (what it moves with). For example,
`circle@save 420 300 40 color=green fill=soft anim=pulse stay=30`.

`GET /marks` says where each one is, because it goes with the page or the window that it is on: its `name` (null without one), its
`kind`, the `area` that it is about, `[x, y, width, height]` on the desktop, and whether it is `away`, hidden until what it was on
is in sight again.

What it drew is apart from what a task draws: here `keep_marks`, `clear_marks`, `erase` and `strike` only change what came this
way. But when the user asks to keep what is on the screen, or to take it away, that counts for these marks too. Each one goes
away after 8 seconds (or what the settings or its `stay=` say), and a card, a pill or a step after 10 minutes, unless `keep_marks` leaves it there. The newest 40 stay.
All of them go with Esc, and when a task uses the mouse or the keyboard, because the screen changes. What would fall on no
screen, or on one that the app may not see, is not drawn.

## Result

| Field | |
| --- | --- |
| `run` | The number of the task in this session |
| `end` | `finished`, `finished_unverified` (sent, but not seen on the screen), `finished_without_action`, `answered`, `asked`, `stopped` or `failed` |
| `note` | What the model said: the answer, the question or a summary |
| `reason`, `reason_text` | Why it stopped or failed: a fixed code, and the same in English |
| `posted` | Whether any click, key or text reached the system |

`after` is a position in the session, not the number of a task. If two programs send tasks at the same time, the first result
may belong to the other one.
