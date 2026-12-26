# The recipes that come with the app

`src/core/memory/catalog.json` has the recipes that go inside the app, so that it does the usual tasks well before it has
learned anything. They are hints: the model still decides with the screen in front of it. A bad hint is worse than none, so
a recipe goes in only when `prove.py` has seen that it works and that it helps. The rest wait in `pending.json`, each one with
the reason.

## What proven means

`prove.py` asks the app for the same task with the recipe and without it, with the real model and each time from zero: a new
data folder, a new browser profile and, on Linux, a screen of its own. A recipe goes in when:

- it works three times out of three with it, and once with each sentence if its task has more. Every run of those steps with
  that app counts, also the ones that failed;
- it is better than having none: more tasks done, at least one request less, or the same requests in 15 % less time;
- the app finds it by the words of the task, in the three languages of its test.

Whether the task is done is read from the page, from the settings of the browser or from the files, never from what the model
says. It works when that is so and the app says that it finished: «sent, unverified» is not enough.

The sites that ask for an account are tested on a local copy (`replicas/`), with the shortcuts and the addresses of their
official help and nothing else. The recipe says so: `"tested": "replica"`, and `sources` has the pages of that help.

## For each version

    python3 tools/catalog/prove.py --app target/release/skydive-for-all --browser /usr/bin/chromium \
        --key-file key.txt --lanes 4 --write

It tests again the ones that go out and compares them with what they take without the recipe, which is measured only the
first time: the catalog has those figures. With `--write`, the new ones go to the catalog, and one that fails is not given
on this system any more (`not_on` has the reason), or goes back to `pending.json` if it was not proven on any other. The next
version tests it again. Nothing is written about one with less than three runs. It ends with 1 if any failed or was left half
tested.

A run costs about 0.01 USD. `--budget` is the most that all of them can spend, 1 USD if it is not said, and none begins with
less than 0.05 left for it, which no run has ever needed. The money of the runs that do not count is counted too. The app
counts it at the prices of the model that it comes with, so `--set` cannot change the model.

A run says nothing about a recipe when the browser or the app did not open, when OpenAI did not answer or when there was
something else on the screen. That one is `not run`: it is tried once more, and it does not count. Everything stops when it
happens twice in a row, when there is no money for another one, at the first 429 or key that is refused, when somebody
presses Esc and with Ctrl+C. What had begun ends; after a 429, it is stopped at once and it does not count, and OpenAI is not
asked again. What had ended is judged and written as always, and the same line with `--first` goes on from there.

YouTube and Google may take a browser without an account for a robot, above all after many visits from the same connection.
Then they show nothing else for hours. That is `not run` too: the rest of the runs of that recipe are left for another day, and
the ones of other sites go on.

`--runs 0` only looks at what is written of that app in the work folder (`prove/`, or the one of `--work`), without running
anything. There, `runs.jsonl` has every run, and `runs/` what the app wrote in each one and the last screen, which is where to
look when one goes wrong. `--simulated` uses no model and no money: it is to test the tool itself. Two of these can run at the
same time with another `--port`: each lane uses two.

The requests are the figure to look at. The seconds of the same task go from 3 to 30 with how busy the model is, so they say
something only when both ways were measured at the same time. When the requests are the same and the ones without the recipe
are of another day, the tool asks for `--arms with,without`.

It needs Python 3.10 or later and nothing else and, on Linux, `sway` and `grim`.

## On Windows and macOS

    py tools\catalog\prove.py --app skydive-for-all.exe --browser "C:\Program Files\Google\Chrome\Application\chrome.exe" --key-file key.txt --write

There the tests have the screen, the keyboard and the pointer of whoever has the computer, and nobody can touch them
meanwhile. The best place is a computer, or an account of it, with nothing of anybody: with `--nobodys-computer`, everything
is tested and nothing has to be prepared.

Anywhere else, the tool writes in the settings of the app what it may see and do. The screen goes to the model only while
everything on it was opened by the test (`only_new_windows`), no program that is installed can be opened (`blocked_apps`) and
there is no way to change to another window, nor to open the ones that show the folders and the printers (`blocked_keys`). So
nothing of anybody can be there:

- the windows, closed; on Windows, minimized is enough, but not for the ones of the browser of the test nor for the app that is
  installed;
- on Windows, the taskbar hidden (its settings, «Automatically hide the taskbar») and the desktop without icons (right
  click, View);
- on a Mac, the desktop without icons: `defaults write com.apple.finder CreateDesktop false; killall Finder`, and `true` to
  have them back. The menu bar can stay, if it has nobody's name;
- on a Mac, the Dock hidden, because it shows the windows that are minimized and the last documents:
  `defaults write com.apple.dock autohide -bool true; killall Dock`, and `false` to have it back;
- on a Mac, the terminal needs the permissions of the app, Accessibility and Screen Recording: macOS looks at who opened it.
  `--app` is the executable, in `Contents/MacOS/`.

Before paying for anything, the tool looks at the screen once without a model, and says what is in the way. What this
computer has of its own is added to those lists: a layer that shows nothing of anybody and is always there, with
`--set "ignored_overlays = …"`, and the shortcuts of a window manager that change to another window, with
`--set "blocked_keys = …"`.

The tasks that open something else (`programs`) are left out there: the settings of Windows show the account, Explorer and
Finder the files, and to save a page as a PDF, the folders and the printers. So does the shortcut that saves an event of the
calendar, when the page does not take it. They need `--nobodys-computer`. WhatsApp is tested with its web copy already open,
as the program cannot be opened.

Chrome or Chromium are better than Edge, which signs a new profile in with the account of Windows, so that the name of
whoever has it can be on the screen, and which may keep its settings elsewhere: `browser-dark` reads them.

A recipe that was proven on one system is given on the others too when it is only for the web, with Cmd in the place of
Ctrl on a Mac. There is one exception: on Windows, `whatsapp-message` opens the program, which these tests cannot do. Its help
gives it the same shortcuts as the web copy, which is what is tested. When a recipe does not work on a system, the run with
`--write` takes it out of that one only. The first time there, it is compared with what it takes without it where it was
proven, if the task is the same: the pages and the model are. If it is not better than that, it is not taken out: the tool asks
for `--arms with,without`, because there it may take more without it too.

## On an iPhone

`src/phone/catalog.json` has the ones for an iPhone, `phone/pending.json` the ones that wait for one with those apps, and
`phone.py` tests them, with the same rule. It needs the hand of the iPhone running, as the app does, and the apps with an account
in them:

    python3 tools/catalog/phone.py --app APP --pending --look
    python3 tools/catalog/phone.py --app APP --key-file key.txt --pending --only shop-search,watch-search --budget 0.60
    python3 tools/catalog/phone.py --app APP --pending --only shop-search,watch-search --runs 0 --write

- Before: the app that drives the iPhone, closed; the iPhone without its lock, in Do Not Disturb, and each app opened once by hand,
  past what it asks the first time. Nobody touches it meanwhile. The model sees what there is in those apps, as always.
- It closes the app in the apps switcher before each run: where it was left would be the beginning of the next one. And it looks at
  its first page: if what the run looks for is already there, as in a shop that shows what was looked for the last time, it has to
  be seen in the end in something that was not there. An app that opens where it was left may end as it began: that run comes out
  as `BAD` and says so, and if its picture shows that it was done, `--runs 0 --good google-search-with-2` corrects it.
- Few people have every app of `watch-search`. A recipe is tested with the ones that are on the phone, and its proof says in
  `missing` which ones were not; with none of them, nothing is paid for. `--look` opens and closes them all once, for free, and
  says which ones are there.
- The ones that write to somebody need to know to whom, with `--me "WhatsApp=NAME"`: whoever has the phone, as that app calls them,
  or somebody who knows. That name has to be on top of the screen in the end, where a chat says who it is with, and it is not
  written down, but it is in the pictures. In Gmail, your own address: it is known by what arrives. The ones with a `careful` in
  their task, which says why, are only run with their name in `--only`: a post that everybody would see, and a car that would come.
- Once something was asked for, it is never asked for again: if nobody can say what came out, that run does not count. Ctrl+C stops
  at once what is being done in the phone.
- Nothing is ordered or paid for: the recipes stop before the last button, and the app refuses it. Of a car, only its price is asked
  for.
- What is on the screen is read from the names that iOS gives, which do not say what is written in a field: what was not sent is not
  there. But what was looked for can be also in a list of suggestions, and a song in a list that does not play. So look at `last.jpg`
  in the folder of each run, in `prove/runs/`, before `--write`, which only goes with `--runs 0`. One that was not done is told with
  `--bad shop-search-with-1`. Those pictures are of somebody's phone: git ignores the folder, and it is to be deleted in the end.
- A run costs about 0.03 USD, and a recipe that was never measured, from 6 to 12 of them.

A recipe there is as the others, but for `systems`, which it does not have. Its steps are for a finger: `open_app` alone in its
step, because that reply ends there, and what a button is called in English and in Spanish instead of shortcuts. After the name of
the app, `open_app` can have a link of the ones that `src/phone/links.rs` has for it. It is not opened if it has something that the
user has not said, so the steps go on without it too, after an `else`. Its task has, for each sentence, the `app` that has to be in
front (its identifier) and what has to be seen in it, `expect`, a regular expression; `{code}` is another number each time, and
`{me}`, who `--me` says for the app of `me`. A check looks for something anywhere on the screen, `shows`, or only at its top, `top`.

## A new recipe

1. Write it in `pending.json`:

   | | |
   |---|---|
   | `name` | how the tool and the tasks call it |
   | `systems` | `windows`, `mac`, `linux`; without it, all of them. The tool takes out the ones where it fails, and `not_on` says why |
   | `many` | `true` if it is for many tasks, as the keys of a player: what the user learned for one of them does not hide it for the others |
   | `sends` | `true` if what it does goes out to somebody and cannot be called back: it is not given to whoever takes it back, wants it later or will press the last button themselves, and the model is told to leave it written |
   | `when` | what it is for, in English: the model reads it |
   | `said` | how people ask for it, in `en`, `es`, `fr`, `de`, `pt` and `it`. The first one is a sentence, with gaps for what changes: `play {song} on YouTube`. The others can be shorter and have several words for the same: `play\|put\|watch {song} on YouTube`, `write\|send … Gmail`. The small words, `on`, can be said or not, unless they have a `=`: one of `=on\|by` has to be there. `{=name}` is only what somebody can be called: `tell {=name} =on\|by WhatsApp` is not for «tell Ana that I saw it on WhatsApp» |
   | `not` | the words that say that it is another task, in any language: `full screen`, for the one that plays a song. They count in the order that asks for it; with `…` before them, `… as a draft`, in the whole request; with `…` after them, `to the left …`, only before what somebody is told, which can be anything |
   | `app` | the app it is for, if it is only for one |
   | `steps`, `avoid` | for the model, in English: up to six and up to two. `mod+` is Cmd on a Mac and Ctrl elsewhere. Shortcuts and addresses before buttons: they do not depend on the language or the design |
   | `tested`, `sources` | `site`, `replica` or `app`, and the official pages that say those shortcuts and addresses |

   One out of place is worse than none, so the app is strict: the words of a phrase have to be said in that order from where
   an order begins, and nothing of `not` in it. `src/core/memory/asked.rs` says how it is.

2. Write in `requests.txt` how anybody would ask for it, `NAME|request`, and what is close to it and it is not for, with `-`
   in the place of the name. `cargo test what_anybody_asks -- --nocapture` says which ones do not find it, and it fails with
   one that finds it and should not. What was written to be found always is, so ask somebody else for some, and look at them
   only at the end.

3. Write its task in `tasks.json`, with the same name:

   | | |
   |---|---|
   | `say` | the request, in three languages: `in` is the one of the browser. Any other key can be used in `check` as `{key}`. A date that has to be still to come is in the month after this one, `{month} {year}`; `{mon}` is how the pages begin that month, however short: `jan`. One without a year is always to come |
   | `start`, `warm` | the pages that are open at the beginning, and for how many seconds: a video that has just been opened still shows its buttons |
   | `replicas` | which file answers for which site. There, what is typed is taken from a field and not from the keys, which on Windows and macOS do not say each letter that a program types |
   | `check` | what has to be so at the end. In each one, every part: `url`, `js` (with `site`), `file` (in the downloads), `answer`, `preference` (of the browser) with `is`, `not_visited`, `run` (a command) with `gives` |
   | `programs` | what it opens besides the page, on Windows and macOS: there it is only run with `--nobodys-computer` |
   | `before`, `after` | commands that leave the computer as it has to be before the task, and as it was after it. If one of `before` fails, nothing is run and `after` neither: that is how to say that there is something of somebody |
   | `on` | what is different on a system: `{"windows": {"start": […]}}` |

4. Look at what the app does with it, once, and then prove it:

       python3 tools/catalog/prove.py … --pending --only NAME --runs 1
       python3 tools/catalog/prove.py … --pending --only NAME --write

What helps is what the model does not know or what lets it write several commands at once: it receives a new image after
each reply. So a step of a recipe is one reply:

- everything up to the next time that it has to look goes in the same step: `key ctrl+alt+n, type {name}, wait 1500`;
- before a `type`, a shortcut with a letter and not with a sign: `alt+/` is Alt, Shift and 7 on a Spanish keyboard, and when it
  does nothing, the word ends up in the document;
- a `wait` goes only at the end. It is over as soon as the screen changes, and what comes after it in that reply is not
  sent. For the same reason a long one costs nothing, and two in a row are of no use;
- a click on something that moves is refused, and what appears with the pointer hides again. In a player, a key, or stop it
  first.

What the model already does well needs no recipe, and most of what looks useful turns out to be that. These were measured
without one and are left out: a WhatsApp to a number, finding mail and marking it as read, clearing the history of the
browser, the permissions of the sites, reopening closed tabs, counting the words of a document, a timer, looking for flights,
the way to a place in Maps. And, once each, looking for something in Amazon, Vinted, Spotify or Prime Video and asking ChatGPT:
it knows the addresses of their searches.

The numbers (`f12`) are for ever: the app remembers with them what each user forgot. The tool gives them; `next` is the
one that nobody has had. If a recipe takes the place of others, `replaces` has their numbers.

`cargo test` looks at the catalog and at what each request finds; `python3 -m unittest discover tools/catalog`, at the tool,
the tasks and the ones that wait. It also says which recipes are no longer as they were proven: with another step, or another
task, they have to be proven again.
