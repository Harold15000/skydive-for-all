# The recipes that come with the app

`src/core/memory/catalog.json` has the recipes that go inside the app, so that it does the usual tasks well before it has
learned anything. They are hints: the model still decides with the screen in front of it. A bad hint is worse than none, so
a recipe goes in only when `prove.py` has seen that it works and that it helps. The rest wait in `pending.json`, each one with
the reason.

## What proven means

`prove.py` asks the app for the same task with the recipe and without it, with the real model and each time from zero: a new
data folder, a new browser profile and, on Linux, a screen of its own. A recipe goes in when:

- it works three times out of three with it. Every run of those steps counts, also the ones that failed;
- it is better than having none: more tasks done, at least one request less, or the same requests in 15 % less time;
- the app finds it by the words of the task, in the three languages of its test.

Whether the task is done is read from the page, from the settings of the browser or from the files, never from what the model
says. It works when that is so and the app says that it finished: «sent, unverified» is not enough.

The sites that ask for an account are tested on a local copy (`replicas/`), with the shortcuts and the addresses of their
official help and nothing else. The recipe says so: `"tested": "replica"`, and `sources` has the pages of that help.

## For each version

    python3 tools/catalog/prove.py --app target/release/skydive-for-all --browser /usr/bin/chromium \
        --key-file key.txt --arms with --lanes 4 --write

It tests again the ones that go out and compares them with the figures without a recipe that the catalog already has, which
only the first time have to be measured. With `--write`, the figures go to the catalog, and one that fails is not given on
this system any more, or goes back to `pending.json` if it was the only one where it was proven. Nothing is written about one
with less than three runs. It ends with 1 if any failed or was left half tested.

Each run costs about 0.01 USD, and `--budget` is the most that it can spend. It asks OpenAI for the smallest thing before and
after, and with a 429 it stops: what was running does not count.

`--runs 0` only looks at what is written in the work folder (`prove/`, or the one of `--work`), without running anything.
There, `runs.jsonl` has every run, and `runs/` what the app wrote in each one and the last screen, which is where to look when
one goes wrong. `--simulated` uses no model and no money: it is to test the tool itself.

With Ctrl+C, what has begun ends and counts, and nothing else begins; `--first` goes on from there. Two of these can run at
the same time with another `--port`: each lane uses two.

The requests are the figure to look at. The seconds of the same task go from 3 to 30 with how busy the model is, so they say
something only when both ways were measured at the same time.

It needs Python 3.10 or later and nothing else and, on Linux, `sway` and `grim`.

## On Windows and macOS

There is only one screen, and it is the one of whoever is using the computer: nobody can touch it meanwhile.

    py tools\catalog\prove.py --app skydive-for-all.exe --browser "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" ^
        --key-file key.txt --arms with --write

What the app may see and do there is limited by its own settings, which the tool writes: the screen goes to the model only
while everything on it was opened by the test (`only_new_windows`), it does not open the browser from the menu or the
programs that have an account in them (`blocked_apps`), and it does not change to other windows (`blocked_keys`). So before
starting, close or minimize what is open, or use an empty desktop: a run that sees something else stops without sending it.
The browser has a profile of its own and no sound, and it has to be in front: nothing is measured while the keyboard is
somewhere else.

On a Mac, `--app` is the executable inside the installed app (`Contents/MacOS/`), which already has the permissions for the
screen and the keyboard.

A task that opens another program, as the settings of Windows, waits until `--allow` names it: `--allow systemsettings`. That
program shows the account of whoever is there, so it is for a computer without anybody's data.

`--set 'name = value'` adds any other setting of the app: `--set 'ignored_overlays = Some.Window.Class'` for a transparent
layer of another program that is always on top.

A recipe that was proven on one system is given on the others too when it is only for the web, with Cmd in the place of
Ctrl on a Mac. When it does not work there, the run with `--write` takes it out of that system only. The first time there, it
is compared with what it takes without it where it was proven: the pages and the model are the same. Only the requests, as
the seconds are of another computer.

## A new recipe

1. Write it in `pending.json`:

   | | |
   |---|---|
   | `name` | how the tool and the tasks call it |
   | `systems` | `windows`, `mac`, `linux`; without it, all of them |
   | `when` | what it is for, in English: the model reads it |
   | `said` | how people ask for it, in `en`, `es`, `fr`, `de`, `pt` and `it`. The first one is a sentence, with gaps for what changes: `play {song} on YouTube`. The others can be shorter and have several words for the same: `play\|put\|watch {song} on YouTube`, `write\|send … Gmail` |
   | `not` | the words that say that it is another task, in any language: `full screen`, for the one that plays a song |
   | `app` | the app it is for, if it is only for one |
   | `steps`, `avoid` | for the model, in English: up to six and up to two. `mod+` is Cmd on a Mac and Ctrl elsewhere. Shortcuts and addresses before buttons: they do not depend on the language or the design |
   | `tested`, `sources` | `site`, `replica` or `app`, and the official pages that say those shortcuts and addresses |

   One out of place is worse than none, so the app is strict: the words of a phrase have to be said in that order from where
   an order begins, and nothing of `not` in it. `src/core/memory/asked.rs` says how it is.

2. Write in `requests.txt` how anybody would ask for it, `NAME|request`, and what is close to it and it is not for, with `-`
   in the place of the name. `cargo test` says which ones do not find it, and which ones find it and should not. What was
   written to be found always is, so ask somebody else for some, and look at them only at the end.

3. Write its task in `tasks.json`, with the same name:

   | | |
   |---|---|
   | `say` | the request, in three languages: `in` is the one of the browser. Any other key can be used in `check` as `{key}` |
   | `start`, `warm` | the pages that are open at the beginning, and for how many seconds: a video that has just been opened still shows its buttons |
   | `replicas` | which file answers for which site |
   | `check` | what has to be so at the end. In each one, every part: `url`, `js` (with `site`), `file` (in the downloads), `answer`, `preference` (of the browser) with `is`, `not_visited`, `run` (a command) with `gives` |
   | `programs` | what it opens besides the browser, for `--allow` |
   | `before`, `after` | commands that leave the computer as it has to be before the task, and as it was after it |

4. Look at what the app does with it, once, and then prove it:

       python3 tools/catalog/prove.py … --pending --only NAME --runs 1
       python3 tools/catalog/prove.py … --pending --only NAME --write

What helps is what the model does not know or what lets it write several commands at once: it receives a new image after
each reply. So a step of a recipe is one reply:

- everything up to the next time that it has to look goes in the same step: `key ctrl+alt+n, type {name}, wait 1500`;
- a `wait` goes only at the end. It is over as soon as the screen changes, and what comes after it in that reply is not
  sent. For the same reason a long one costs nothing, and two in a row are of no use;
- a click on something that moves is refused, and what appears with the pointer hides again. In a player, a key, or stop it
  first.

What the model already does well needs no recipe, and most of what looks useful turns out to be that. These were measured
without one and are left out: a WhatsApp to a number, finding mail and marking it as read, clearing the history of the
browser, the permissions of the sites, reopening closed tabs, counting the words of a document, a timer, looking for flights,
the way to a place in Maps.

The numbers (`f12`) are for ever: the app remembers with them what each user forgot. The tool gives them; `next` is the
one that nobody has had. If a recipe takes the place of others, `replaces` has their numbers.

`cargo test` looks at the catalog and at what each request finds; `python3 -m unittest discover tools/catalog`, at the tool,
the tasks and the ones that wait.
