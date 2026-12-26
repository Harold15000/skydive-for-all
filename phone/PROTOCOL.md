# The link with the hand

The **hand** is the small program that runs on the phone (`phone/ios`). It takes pictures of the screen, says what is on it and
makes the gestures it is asked for. It decides nothing: the app on the computer does.

They talk over HTTP/1.1 with JSON. This file is the contract: the app (`src/phone`), the hand and the fake hand of the tests
(`tests/phone/fake.rs`) keep to it.

## Who may ask

- The hand listens **only on 127.0.0.1** of the phone, port 47630 (`SKYDIVE_PORT` changes it). From the computer it is reached over
  the cable; in the simulator, 127.0.0.1 is that of the Mac.
- On iOS, `SKYDIVE_ALONE` tells it that nobody but itself will take it away from the front, which has to happen before it listens.
- It gets a token when it is started, in the environment variable `SKYDIVE_TOKEN`: 32 characters or more. **Without one it does
  not listen**: it says why and ends. The hand does not keep it anywhere on the phone; the app of the iPhone, if it is there, has it in its
  own folder, which is closed to the other apps.
- Every request brings `Authorization: Bearer <token>`. Without the right one: 401, whatever it asks for, before reading the rest.
  The comparison takes the same time wherever they differ.
- A request with an `Origin` header comes from a web page: 403.
- At most 16 KB of headers and 64 KB of body: with more, 400 and the connection is closed. At most 16 connections at a time: one more gets
  a 503 and is closed. Whoever has not shown the token in 10 seconds is cut off, and is the first to leave when there is no room.
- The hand writes neither what is typed, nor what is read, nor the token in a log. iOS does write in that of the phone, where it stays, what its
  own tools for tests are asked for: how the things on the screen are called and what is written in a field. Of a password they only get dots.
  Xcode, on the Mac, would keep every key that is pressed and the title of every page: XCTest is made to tell it nothing from before the hand
  listens, and the hand does not start otherwise. Its log is left with how it was started, the token included, for this user only.
- Nothing that is seen stays on the phone: the test that carries the hand would make a video of the screen by itself, and the hand does not start
  if that is not forbidden.

Any other app of a real phone can reach that port. The token is what keeps it closed.

### Where it is

`phone/ios/start` leaves it written for the app in `phone/link.json`, in the data folder, that only its user can read (0600). Each start
writes another token, so the app reads the file again when the hand is not there or does not know its token:

```json
{"place": "cable", "port": 47630, "device": "00008150-000A1B2C3D4E5F60", "token": "…", "apps": [{"id": "…", "name": "…"}]}
```

- `place`: `local`, a port of 127.0.0.1 of this computer, which is a simulator or something that another program forwards; or `cable`,
  that port of the iPhone with the identifier `device`. Without `device`, the only iPhone there is.
- `apps`: those that a person can open, as the Mac sees them. Only with a real iPhone, where iOS does not tell the hand which ones there
  are. The app adds to them what `/v1/apps` says.

## In general

- The answers stay on the same connection (keep-alive), and the hand does not close one that is idle. One connection answers in
  order; for two things at a time, two connections.
- A question is answered in 2 seconds at most, and an order in 3 more than what it lasts. If the system takes longer, 504.
- An app that is leaving, or that has just been opened, does not say what it has. Then the hand asks again for almost two seconds, and only after
  that it is a 500: no picture is given without having been able to look at what has the keyboard.
- Points and rectangles are in **points of the screen as it is turned now**, from its top left corner. The hand turns them into those
  of the device. A rectangle is `[x, y, w, h]`.
- In a body, a name that is not here, or something of another kind, is a 400: a check with a letter changed would be a check that nobody
  makes. In an address, one that is not here changes nothing, and what is not plain goes with `%`: `name=Sign%20in`.
- What goes wrong comes with its status and `{"error": "<code>", "message": "<for a person>"}`:

| status | code | what it means |
|---|---|---|
| 400 | `bad_request` | it cannot be read, or something is missing |
| 401 | `no_token` | |
| 403 | `from_a_page` | it brings `Origin` |
| 403 | `secure_field` | a password or a passcode would be read or written |
| 404 | `not_found` | there is no such question |
| 404 | `no_app` | no app with that id |
| 409 | `moved` | what had to be there is not: nothing was done |
| 422 | `bad_key` | there is no such key |
| 422 | `not_selected` | `cmd+a` did not select what is written |
| 423 | `locked` | the phone is locked: it is neither looked at nor touched |
| 500 | `failed` | the system refused; `message` has its words |
| 503 | `busy` | too many connections are open |
| 504 | `timeout` | the system did not answer |

### An element

```json
{"id": "4389091072.144", "role": "Button", "label": "Add", "frame": [16, 293.3, 370, 52],
 "enabled": true, "selected": false, "secure": false, "lines": false, "search": false}
```

- `id`: the same for as long as the element lives. It means nothing else, and is not enough to know it by: a list that moves gives the
  one of a row that goes to another that comes.
- `role`: `Button`, `Hyperlink`, `MenuItem`, `CheckBox` (switches too), `RadioButton`, `TabItem`, `ListItem`, `Edit` (whatever takes
  text), `ComboBox`, `Slider`, `Key` (of the keyboard on the screen), `Keyboard`, `Document` (a web page), `List`, `Pane` (something
  that scrolls), `Text`, `Image`, `Group` (any other).
- `label`: what it is called. A row or a button without a name is called as the texts that it has inside, or as its pictures. For a field,
  never what is written in it.
- `selected`: it is the chosen one, or the switch is on. A row that is one with its switch gives only the switch, with the name of the row: a
  touch anywhere else in it does nothing.
- `secure`: it takes a password or a passcode.
- `lines`: Return writes another line in it, and does not leave it.
- `search`: it is a field to search in: Return searches.

## Questions

### `GET /v1/hello`

`{"hand": 1, "system": "iOS 27.0", "model": "iPhone18,1", "simulator": true}`. `hand` is the version of this contract. Nothing that
tells whose phone it is.

### `GET /v1/state`

```json
{"app": {"id": "com.apple.mobilesafari", "name": "Safari", "pid": 54824}, "under": null,
 "size": [402, 874], "scale": 3, "turn": 1, "locked": false, "focus": null}
```

- `app`: the one in front. With a notice of the system over it, and at the home screen, `com.apple.springboard`.
- `under`: the app that is still seen besides the one in front, as in `app`: the one behind a notice of the system or, for less than a second while
  an app gives its place to another, the other one of the two. In that second, either of them can be the one in `app`. With the apps switcher
  open, which shows pages of any of them, `{"id": "*", "name": "", "pid": 0}`. Otherwise, `null`.
- `turn`: 1 upright, 2 upside down, 3 and 4 on its side, as `UIInterfaceOrientation`. `size` is already turned.
- `focus`: the element that has the keyboard, or `null`. With a keyboard on the screen and nobody that says that it has it, as with the code
  of Screen Time, it is a password for all that is known: an `Edit` without a name, `secure`, in the place of the keyboard. A menu that opens
  over the keyboard of a field does not take it away from it. What an app draws to take a code, if it says that it is a field and not that it is a
  password, is given as what it says.
- `locked`: the lock screen is there. iOS says so a second and a half after the button is pressed.

It is asked all the time: it takes a few milliseconds.

### `GET /v1/screen?quality=60&seen=<hash>`

The picture, `image/jpeg` and baseline, in the pixels of the device and **never turned**: `X-Turn` says how to turn it. 304 without a body
if it is the same as `seen`. Both bring:

- `X-Hash`: of this picture. The same screen gives the same one.
- `X-Turn`, `X-Size` (`402x874`, turned) and `X-App` (the id of the app in front).
- `X-Under`: the id of `under`, only if there is one. What is seen in the picture is of that app too.
- `X-Cover`: `x,y,w,h;x,y,w,h`, only if there is something that must not be seen: with the keyboard in a secure field, that field and
  the keyboard on the screen, since the phone shows the last letter for a moment, or all of the screen if it is not known where they are. Who asks
  for the picture paints over them **before keeping it anywhere**. It is looked at before and after taking the picture. iOS often leaves that
  keyboard out of the picture by itself: the cover comes all the same.

When the keyboard comes to a secure field, or that field goes somewhere else, iOS says at once where it will be, and the page is still moving. The
picture waits until the screen has been still for a moment: that one, and only that one, comes from 0.7 to 1.6 seconds later.

A new picture can bring one more:

- `X-Keyboard`: `x,y,w,h`, all that comes out with the keyboard of the screen and covers what was there: also the words that it proposes, and
  what the app puts over it. In a secure field too. Without a keyboard, or with one of metal, it does not come. While the keyboard is still
  moving, it can say where it is going to be. Who compares pictures knows with it what has only been covered.

### `GET /v1/at?x=200&y=342`

`{"lineage": [<element>, …]}`: what a touch there would reach, and what it is in, from the inside out: at most 12. `[]` if there is
nothing. It is what the finger reaches also where iOS says another thing, as it does at the picture of some tabs, of some buttons of a bar
and of the icons of the home screen.

What another app shows in the one in front, such as the sheet to share or the one to choose a photo, is told as if it were of that one, here
and in the rest. One that has just come out can take a second or two to say what it has: until then, this gives what is behind it.

### `GET /v1/controls?name=Done`

`{"controls": [<element>, …]}`: what can be touched on the screen now and whose label contains that name, without looking at capitals
or accents. A touch in the middle of its `frame` is for it: what is covered there, has there something else that can be touched, or is out of the
screen, is not given. Of a box or a radio button with its words, as those of a web page, `frame` can be only that of the box. Each one comes after
those that contain it. Neither the keys of the keyboard nor the words that it proposes are given. Without `name`, all of them.

With `hidden=1`, also those that a finger does not reach now, because the keyboard or another thing covers them or because they are out of the
screen. The `frame` is then only where iOS says that each one is, and not a place to touch it. What an app has not made yet, as the far rows of a
long list, is not there either.

### `GET /v1/value?id=<id>`

`{"value": "…"}`: what is written in the field that has the keyboard. 409 if it is another one; 403 if it is secure.

### `GET /v1/apps`

`{"apps": [{"id": "com.apple.reminders", "name": "Reminders"}, …]}`: the ones that a person can open and iOS tells the hand of. On a real
iPhone they can be a few, or none.

## Orders

One gesture at a time: the others wait for their turn. The answer, `{"ms": 285}`, comes when the system has confirmed it, a couple of
tenths of a second after the finger is up. One that is still waiting when its connection is closed is not done.

### `POST /v1/touch`

```json
{"fingers": [[[200, 700, 0], [200, 300, 250], [200, 300, 330]]], "on": <element>}
```

Each finger is a list of two or more `[x, y, ms]`: it goes down at the first, passes through the others at those times and goes up at the
last. Two points with the same place are a finger that waits there. A finger that goes down again is another list: a double tap has two,
one after the other, with at least 40 ms between them. iOS can shorten the time in which no finger is down. Three of 40 ms, one each 90 ms, select
all that is written in a field, also in one of a page or with a keyboard of digits. If it has several paragraphs, only the one that is touched; and
after the last letter, only the last word: the place to touch is the left edge of the field. A point that is not on the screen as it is turned now is
a 409, and nothing is touched.

A page goes as far as the finger that moves it, less its first dozen points, which are lost in deciding that it is not a touch. A finger that rests
before going up does not stop it: it goes on by itself. One that trembles a point before going up does.

`on`, if it comes, is an element as `at` or `controls` gave it: it has to be still what a touch at the first point reaches, or what that
is in with nothing in between that can be touched: a list does not stand for the row that is there now. It is the same one if it has that role and
that label, and besides that `id`, or that place (2 points more or less) in the same process, whose number is what an `id` has before its dot:
what is drawn again can get another id, and another row can get this one. A field with that `id` is the same one too if one of the two has no name.
If something else is there, 409 and nothing is touched. The hand keeps no memory of what it gave.

`"on": null`, written, is for a place where there was nothing to touch. If there is now something of the first ten roles, from `Button` to
`Slider`, or a `Key`, 409 and nothing is touched. Without `on`, it is touched whatever there is.

At most 10 seconds and 10 fingers.

With the keyboard in a secure field, a touch where the keyboard of the screen is, or on a key with one digit, is refused: 403.

### `POST /v1/type`

`{"text": "Buy milk", "into": <element>}`: writes it as it is, with no corrections. `into`, if it comes, is the element that has to have
the keyboard, compared as `on`; otherwise, 409 and nothing is written. Without the keyboard anywhere, 409 too. In a secure field,
always 403. `\n` is the Return key. At most 200 characters: whoever has more asks several times, and can stop in between.

A Return or a tab can take the keyboard somewhere else. After each one it is looked at again: in a secure field, 403, and nowhere, 409,
and what comes after is not written. `into` is only for what comes before the first one: in a list, each Return opens another row.

### `POST /v1/key`

`{"key": "a", "modifiers": ["cmd"]}`: a character, or `return`, `tab`, `space`, `backspace`, `delete`, `escape`, `left`, `right`, `up`,
`down`. The modifiers are `cmd`, `shift`, `option` and `control`. In a secure field, 403. With another key held, iOS does nothing with
`backspace` and `delete`: 422. With one held, and with an arrow, `escape` or `delete`, it is as if there was a keyboard of metal: that of the screen
can go away for a second. The first one of these that an app gets since it was started takes two seconds more: iOS loses it, so the hand presses
`cmd` alone before. A field of a page loses most of them, and nothing tells it, but for `cmd+a`: iOS says what is selected, so the hand presses it
until all is, for up to three seconds, and otherwise says 422 (`not_selected`). In a page, three taps where a paragraph begins select all of it.
`into`, if it comes, is as in `/v1/type`: with the keyboard in another element, or nowhere, 409 and nothing is pressed.

### `POST /v1/button`

`{"button": "home"}`.

### `POST /v1/open`

`{"id": "com.apple.Preferences"}`: opens it, or brings it to the front as it was. It does not wait for it to be there: `state` tells. One
that is not in `/v1/apps` is tried all the same, and it is the system that says that it is not there (404).

With `"link": "https://maps.apple.com/search?query=toledo"`, that link is opened after it as if somebody had touched it in a page: iOS gives it to
the app if its web says that it is for it, and the app goes where it says, if it knows it. Otherwise it opens in the browser, and `state` tells.
Those are two things, so it can take three seconds more than another order, and with a 500 the app can be there and the link not have been
opened. Once it has answered with a 504 it does not begin to open the link, since nobody waits for it any more, but if it had asked iOS for it already
the app can still go there.
Only links that begin with `https://`, written as the web does, without spaces or letters with accents: anything else is a 400. The hand does not
know which ones an app takes, nor what it does with them: who asks for one has to (`src/phone/links.rs`).

### `POST /v1/awake`

`{"process": 54824}`: iOS stops an app a moment after it leaves the front. This one it will not, for as long as the hand runs: it is for the app
of the phone itself, which works from behind the others. It is no gesture and waits for none, and to ask for it again changes nothing. The answer
is `{}`, or a 500 if iOS does not want to or there is no such process.

## Only in a simulator

### `POST /v1/simulator`

`{"turn": 3}` turns the phone, with the numbers of `state`, and `{"press": "lock"}` presses its side button. They are what the person does
to the phone, not what the hand is for: `phone/check.py` needs them to look at what comes after. On a real phone, 404.
