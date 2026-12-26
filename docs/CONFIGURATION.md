# Settings

Skydive for All keeps its settings in `skydive-for-all.conf`, a text file in its data folder:

| System | Data folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Programs\Skydive for All\data` |
| macOS | `~/.local/share/skydive-for-all` |
| Linux | `~/.local/share/skydive-for-all` (or `$XDG_DATA_HOME/skydive-for-all`) |

**The everyday ones are in the window of the settings**, which opens with the app. It is also in the menu of the capsule, with
`skydive-for-all ctl panel`, or by opening the app again. What you change there counts at once and is kept in the file: only the
line of that setting changes, and your comments and any line that the app does not know stay as they are.

**The rest are changed by hand.** The app writes the file the first time it starts, with every setting of your system commented
out. Remove the first `#` of a line, change its value and restart the app. What the window also shows does not need the restart:
it is read again each time the window opens.

Yes/no settings accept `yes`, `no`, `on`, `off`, `true` and `false`. Lists are separated by commas.

## Language and voice

| Setting | Default | What it does |
| --- | --- | --- |
| `language` | `auto` | Language of the capsule and its menu: `auto` (the language of the system), `en` or `es`. The environment variable `SKYDIVE_LANG` wins over it. You can *speak* any language. |
| `voice_languages` | `auto` | Languages the transcription should expect, as two-letter codes: `es, en`. `auto` expects the language of the system plus English, and nothing in particular on an English system. |
| `words` | | Names the transcription should know: people, projects, products. |
| `talk_key` | `right_ctrl`; on a Mac, `right_cmd` | The key you hold to talk. Choose `pause` or `f13`… `f24` to keep Right Ctrl as a modifier. Many keyboards let go of Pause at once, even if you hold it: with one of those, it only works for hands-free. On a Mac it is the right ⌘, and it can be `right_option` or `right_ctrl`. |
| `swallow_talk_key` | `yes` | Not on a Mac. Apps do not see the talk key while Skydive is running, so a click can go out while you are still talking. With `no`, apps see it and every click waits until you release Right Ctrl. |
| `live_ear` | `yes` | In hands-free mode, a second live transcription lets it act while you are still speaking. With `no`, each sentence is transcribed once, at its end: about half the voice cost, and slower. |

## Model and spending

| Setting | Default | What it does |
| --- | --- | --- |
| `model` | `gpt-6.1-terra` | The OpenAI model that looks at the screen and acts. `simulated` makes no requests: it answers what `script` says. |
| `effort` | `low` | Reasoning effort: `none`, `low`, `medium`, `high`. More effort is slower. |
| `tier` | `fast` | OpenAI service tier. Leave it blank to use the standard one, at half the price and slower. |
| `budget_usd` | `5` | The most the app spends in total, over all its sessions, by its own estimate. When it gets there it sends no more requests, nor what you say, and tells you. `0` removes the limit. |
| `max_steps` | `0` | Requests to the model per task; `0` is no limit. |
| `memory` | `yes` | Learn from finished tasks and use what was learned, and remember what you asked after the app is closed. `no` turns all of it off and deletes what you had asked: from then on, that is only remembered while the app is open. |
| `catalog` | `yes` | Use the recipes that come with the app for the usual tasks (messages, mail, videos, documents, meetings), besides what it learned. What it learned comes first, one that fails twice in a row is not used any more, and one that you delete does not come back. With `memory = no` they are not used either. |

## Your own context

| Setting | Default | What it does |
| --- | --- | --- |
| `context_files` | | Files of yours, separated by commas, that the model reads with every order as they are at that moment, so that it knows what you mean. |
| `context_service` | | The address of a service of yours that knows more, searches while you speak and takes long jobs. |

[Your own context](OWN-CONTEXT.md) explains both, with an example that runs as it is.

## Several monitors

| Setting | Default | What it does |
| --- | --- | --- |
| `screens` | `all` | The monitors it may see and use: `all`, or their names separated by commas. To leave some out and see the rest, also the ones you plug in later, put a `-` before their names: `all, -DP-2`. With `-all` it sees none, and neither does it when it cannot tell which ones you leave out, as in `all, DP-2`, or in `all, -right` and `all, -2`, because the place and the number of a screen can change when you plug in another one. `skydive-for-all ctl screens` lists them, and says which ones it sees. The ones you leave out are never captured, and it never clicks or types on them: if the app you ask for is there, it opens another window on one that it sees or, when it cannot, it tells you. |
| `open_on` | `usual` | Where the apps it opens go when you do not say. `usual` leaves each one where it opens by itself, `pointer` takes them to the monitor where the pointer is (on Linux, the one with the focus), and the name of a monitor, to that one. If you name a monitor when you ask for the app, it goes there. |

## Safety

| Setting | Default | What it does |
| --- | --- | --- |
| `only_esc_stops` | `no` | By default any click, key press or real mouse movement of yours pauses the task. With `yes`, only Esc does, as is always the case while it guides you step by step. |
| `blocked_apps` | | Apps where it never acts, besides the usual password managers and the sign-in screens. Each one by its `program` in `skydive-for-all ctl windows` or, on a Mac, by its identifier, such as `com.apple.Notes`: by any other name it only refuses to open it. |
| `blocked_keys` | | Shortcuts it never presses, such as `alt+tab`. A modifier alone (`win`) blocks every shortcut that uses it. |

## Appearance

| Setting | Default | What it does |
| --- | --- | --- |
| `companion` | `yes` | The drop of the capsule, whose light says how the app is. `still` keeps its lights without motion; `no` shows a plain dot. |
| `cursor` | `no` | Windows only: a second cursor that flies to every click, to follow what it does. |
| `mark_color` | `blue` | What it draws on the screen when you ask it to show you something: `blue`, `red`, `yellow`, `green`, `orange`, or any colour as six digits, such as `ff3b30`. |
| `mark_width` | `3.5` | Thickness of those lines, from 2 to 11. |
| `mark_text` | `1` | Size of the letters it draws, from 0.7 to 3. |
| `mark_seconds` | `8` | How long what it draws stays, in seconds, from 2 to 600. |
| `mark_follow` | `yes` | What it draws moves with the page or the window that it is on. With `no`, it stays where it was drawn, unless you ask for that one to follow something. |
| `capsule_in_captures` | `no` | Windows only: let screenshots and recordings show the capsule. The model will see it too. |

The five that start with `mark_` also change by asking for it: "the lines in green and thicker", "leave them longer", "as they
were before". Nothing else in this file does.

## Local control

| Setting | Default | What it does |
| --- | --- | --- |
| `port` | `47613` | Port of the [local API](LOCAL-API.md) on 127.0.0.1. |

## For tests

These are not in the file the app writes, but they work. They exist to try the app on a computer where somebody has their own
things open, without sending any of that to the model.

| Setting | Default | What it does |
| --- | --- | --- |
| `api_url` | `https://api.openai.com/v1` | Another server that speaks the same API. |
| `script` | `script.txt` | With `model = simulated`, a file of the data folder with the commands to run: one per line, `---` between requests. |
| `test_voice` | | A WAV file (16-bit PCM, mono, 24 kHz) that plays the part of the microphone. |
| `only_new_windows` | `no` | Send the screen to the model only if everything on it was opened after the app. Otherwise the task ends without sending it. |
| `allowed_apps` | | With `only_new_windows`: the programs that may be on screen, such as `msedge, calculatorapp`. |
| `test_folder` | | With `only_new_windows`: File Explorer may show this folder. |
| `browser_profile` | | With `only_new_windows`: browsers must run with this profile (`--user-data-dir`). |
| `ignored_overlays` | | With `only_new_windows`: window classes of transparent layers that do not count. |
| `sandbox_marker` | | Linux, with `only_new_windows`: apps must see this file, which exists only inside your sandbox. |
| `launch_prefix` | | Linux: a command that goes before every app it opens, such as a `bwrap` script. |

## The other files of the data folder

| File | What it is |
| --- | --- |
| `key.dpapi` (Windows), `key.txt` (macOS, Linux) | Your OpenAI API key. On Windows it is encrypted for your user with DPAPI; on the others only your user can read it. |
| `signing/` (macOS) | The certificate the installer made to sign the app on this Mac. Without it, the next update has to ask for the permissions again. |
| `drawn_before.json` | How the marks were drawn before the last changes, to put them back when you ask for it. |
| `token` | The secret of the local API. It is a new one each time the app starts. |
| `port` | The port of the local API, while the app is open: the one of the settings, or another if something else has it. |
| `window/` (Windows, Linux) | What the browser keeps to show the window of the settings, apart from your own. You can delete it. |
| `context-key.txt` | The key that your own service asks for, if you wrote one. |
| `context-forget.json` | Your own service has not been told yet to forget what you made the app forget. It goes away once it knows. |
| `lessons.md` | Short lessons the model wrote for itself. You can edit it while the app is running. |
| `recipes.json` | Learned recipes and facts about apps. You can edit it too. |
| `catalog.json` | How the recipes that come with the app did on this computer: uses, successes, the ones you deleted and the ones that a recipe of yours corrects. Delete it with the app closed, and they are all as they came. The recipes themselves go inside the executable. |
| `conversation.json` | What you asked in the last two days, what the app sent, how each task ended and its notes, so that a new order can go on from there. Only your user can read it. Delete it, or use `skydive-for-all ctl forget`, and it is forgotten, also while the app is open. What you ask of an iPhone is in another one, in `phone/`: that command and `memory = no` delete both. |
| `phone/` | What it learns and what you ask with an [iPhone](IPHONE.md), in files with the names of these ones, and `link.json`: where the iPhone is and the secret to use it. |
| `spend.jsonl` | What each request cost, by the estimate of the app. Delete it to start the budget again. While it cannot be read, nothing is asked for and it does not listen, unless `budget_usd` is 0. |
| `idle.json` (Windows) | When you last touched the mouse or the keyboard, so that the app still knows it when it opens again. |
| `logs/` | Technical logs: times, sizes, positions on the screen, the shortcuts that it presses and the names of the apps that it opens or that are off limits to it. They never contain what you say, type or see. |
