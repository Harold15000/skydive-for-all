<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/banner-dark.png">
    <img src="assets/banner.png" alt="Skydive for All: say what you want to do. Windows, macOS, Linux and iPhone." width="860">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/Harold15000/skydive-for-all/releases/latest"><b>Download</b></a> ·
  <a href="#install">Install</a> ·
  <a href="#settings">Settings</a> ·
  <a href="sdk/python/README.md">Python SDK</a> ·
  <a href="docs/BUILDING.md">Build it</a>
</p>

Hold a key, say what you want, and Skydive for All does it on your own desktop: it looks at the screen, clicks, types and
opens apps. It starts **while you are still talking**, and it works with the apps you already have. If you would rather do it
yourself, it [draws on the screen](#it-shows-you-how) to show you how. Tested in English and in Spanish.

<p align="center">
  <img src="docs/images/demo.webp" alt="The capsule while somebody says “add 125 and 375 in the calculator and tell me the result”. It starts before the sentence ends, and then shows the answer: 500." width="860">
</p>

> [!WARNING]
> **It really uses your mouse and keyboard, and it does not ask before each action.** It can send, buy or delete if that is
> what it understood. Stay in front of the screen, and press **Esc** or move the mouse to stop it. This is an early version.

## Install

You need Windows 11 (x64), a Mac with Apple silicon and macOS 14 or later, or Linux (x64) with [Hyprland](https://hypr.land).
You also need an [OpenAI API key](https://platform.openai.com/api-keys) with credit: a ChatGPT subscription does not include API
use.

### Windows

1. Download [`skydive-for-all-windows-x64.zip`](https://github.com/Harold15000/skydive-for-all/releases/latest/download/skydive-for-all-windows-x64.zip) and extract it.
2. Double-click `Install.cmd` and paste your key when it asks.
3. Open **Skydive for All** from the Start menu.

It installs for your user only, without administrator rights. The files are not signed, so Windows may warn you: choose
*Run*, or *More info → Run anyway*, or [build it yourself](docs/BUILDING.md).

### macOS

1. Paste this in Terminal, and your key when it asks:

   ```sh
   curl -LO \
     https://github.com/Harold15000/skydive-for-all/releases/latest/download/skydive-for-all-macos-arm64.tar.gz
   tar -xzf skydive-for-all-macos-arm64.tar.gz
   ./skydive-for-all-0.4.0/install.sh
   ```

2. Open **Skydive for All** from Applications. macOS asks for two permissions: *Accessibility*, to use the mouse and the
   keyboard, and *Screen Recording*, to see the screen. Turn both on in *System Settings*, and the app starts by itself. Choose
   *Allow* when macOS asks once more about the screen, and about the microphone the first time you talk.

Apple has not reviewed the app, so use these lines rather than a browser: macOS blocks unknown apps that a browser downloads. The
installer signs the app with a certificate that it makes on your Mac, so that the permissions last when you update.

### Linux

```sh
curl -LO \
  https://github.com/Harold15000/skydive-for-all/releases/latest/download/skydive-for-all-linux-x64.tar.gz
tar -xzf skydive-for-all-linux-x64.tar.gz
./skydive-for-all-0.4.0/install.sh
```

Then open **Skydive for All** from your launcher. Voice needs `pw-record` (PipeWire) or `parecord` (PulseAudio).

To check a download, compare it with `SHA256SUMS` in the [release](https://github.com/Harold15000/skydive-for-all/releases/latest).
To update, quit the app and run the installer of the new version. Your settings stay. To remove it, see
[Uninstall](packaging/README.md#uninstall).

## Use

A small capsule at the top of the screen tells you what it is doing.

| To | Do this |
| --- | --- |
| Talk | Hold **Right Ctrl**, speak and release it. On a Mac, the key is **Right ⌘** |
| Talk hands-free | Tap that key twice; twice again to turn it off |
| Stop it and take over | Press **Esc**, or just use the mouse or the keyboard |
| Let it continue | Click the capsule and choose *Resume*, or say something new |
| Type instead of talking | Click the capsule and choose *Type a task…* |
| Put it on hold | Choose *Pause* in the same menu, or in the [settings](#settings). It does not listen, look or spend |

Good first tasks: “add 125 and 375 in the calculator and tell me the result”, “search Wikipedia for the Apollo program and
tell me when it ended”, “create a folder called Holidays in Documents”.

### It shows you how

Ask where something is, and it points at it, circles it or leaves a note, on top of any app. Ask it to teach you, and it guides
you: it marks one step, waits for *you* to do it, and marks the next. A step can be a click or something you type.

<p align="center">
  <img src="docs/images/guide.webp" alt="Somebody asks how to export a report as a PDF. The app marks the File menu, then Export as, then PDF document, and moves on when each one is clicked." width="860">
</p>

- “Where do I change the size of the text?”
- “Teach me, step by step, how to export this as a PDF.”
- “Put a note here that says call Ana”, with the pointer on the place.
- “Guide me to sing this over the track”, in a music editor: each word lights up when the playhead gets to it.

While it guides you, your mouse and keyboard do not stop it, because you need them for each step. **Esc** ends the guide and
removes its marks. If it does not notice that you did a step, tell it.

### The drop

When it has nothing to tell you, the capsule is only a drop. Its light tells you what is going on, so you do not have to read
anything. While the microphone is open, it moves with your voice, whatever else it is telling you.

<p align="center"><img src="docs/images/states.png" alt="The drop when it is ready, listening, thinking, working, done, failed and paused." width="860"></p>

If you do not want it moving, or do not want it at all, choose it in the settings or in the menu of the capsule.

## What it can do

- **Start early.** Your words are transcribed as you say them, and steps such as opening an app or clicking begin before you
  finish. The keys that send, delete or close something wait for the whole sentence. For the buttons that do it, it relies on the
  model, which is told to wait.
- **Check before it acts.** Each click is compared with the newest image of the screen. If the target moved or another window
  came up, it looks again instead of clicking blindly. A video playing behind does not confuse it.
- **Work with several monitors.** “Open YouTube on the right screen” opens it there. It sees all your monitors when you ask, and
  goes after a window that opens on another one. You choose which ones it may see.
- **Keep the thread.** “Now the next one”, “do the same on this page”, “put the price we found before”: a new order goes on
  from the ones of the last two days and how they ended, also after you close the app.
- **Learn.** It comes knowing the short way to do common tasks, such as sending a WhatsApp or a mail, playing a video or
  creating a document. After a long task of yours it writes down the short way too, and uses it next time. You can see what it
  learned, and make it forget, in the settings.
- **Know what you know,** if you want: give it [files or a service of your own](docs/OWN-CONTEXT.md), and “open the shop's panel”
  opens yours.
- **Stay in your budget.** It stops for good at 5 USD in total, by its own estimate, until you raise the limit in the settings.
- **Take orders from your programs**, with a [command line](#use-it-from-your-programs), a [local API](docs/LOCAL-API.md) and a
  [Python SDK](sdk/python/README.md).
- **Drive an iPhone,** from your Mac or from an app on the phone itself: [how](docs/IPHONE.md). It is new, and only tried on the
  simulator.

## How fast, how good, how much

Measured on 21 December 2026 with version 0.1.0 and GPT-6.1 Terra on its fast tier. macOS is not measured yet. The tasks were everyday ones, on the web, with files, in apps
and with music and video, mostly in Spanish. Each one was judged by its result, not by what the model said.

| | Windows 11 | Linux |
| --- | --- | --- |
| Tasks done right, with nothing learned | 35 of 37 (33 at the first try) | 33 of 36 |
| Tasks done right, after learning | not measured | 36 of 36 |
| Time per task, median | 3.7 s | 3.0 s; after learning, 2.4 s |
| Cost of the model per task, mean | 0.018 USD | 0.017 USD |
| First action when you talk, median | 1.4 s **before** you release the talk key | 1.0 s **before** you release it |

Read these numbers with care. The same tasks were used to improve the app, and a few were repeated after fixing it or the test
setup. The Linux tasks ran on Sway without a monitor. The last row comes from very few sentences: 4 on Windows and 2 on
Hyprland. Your tasks, your network and your account will give other numbers.

## Privacy and safety

**What leaves your computer.** While a task runs, OpenAI receives images of your monitors, your words, where the pointer was
while you said them, and what the app has learned that applies. If the model asks which apps there are, it gets the names of
those that are open or, on an iPhone, of those that it has. Each order starts with one image of every monitor and goes
on with the one it works on. In the settings you choose which ones it may see: it never captures the others. So that it can
go on from there, it also receives your orders of the last two days with how they ended: what the app answered and, of the
newest, what it typed and noted. Once a task of several steps is over, it receives again what was said and done in it, with a
small image of what was clicked, to learn the short way: not with `memory = no`. While you hold the talk key it also receives
your voice; in hands-free mode, the microphone stays open until you turn it off. The requests to the model ask OpenAI not to
store them. On hold, nothing leaves. If you give it files or a service of your own, OpenAI also receives what they say. There is
no other server, no telemetry and no automatic update.

**What stays.** Your API key, your settings, what it learned and those orders of the last two days are in one folder.
`skydive-for-all ctl forget` deletes the orders, those for an iPhone too, and with `memory = no` they are never on the disk. Logs
have times, sizes, positions on the screen, the shortcuts that it presses and the names of the apps that it opens or that are off
limits to it, never what you say, type or see. On Windows the API key is encrypted for your user; on macOS and Linux it is a file
that only your user can read.

**What it refuses.** It does not act on the usual password managers, on sign-in windows or on a locked session, nor on the apps and
shortcuts that you [block](docs/CONFIGURATION.md#safety): if your password manager is not a usual one, put it there. On Windows and
macOS it does not click or type in the fields that the system marks as passwords.
**On Linux it cannot tell a password field from any other**, so it relies on the model, which is told never to enter passwords.

**What to keep in mind.** The model can make mistakes, and text on the screen could try to mislead it. Close what you would
not show to somebody else, and do not leave it alone with accounts that matter.

## Settings

Open the app, and its settings are in front of you. Every change works at once.

<p align="center">
  <img src="docs/images/settings.png" alt="The settings: at the left, the drop, the state of the app, a tab for the screens, the voice, the drawing, the memory, the spending and the rest, and a button to pause it. It shows two monitors, and a click on one leaves it out." width="860">
</p>

Close the window and the app goes on. It comes back with *Settings…* in the menu of the capsule, or when you open the app again.

Everything is kept in one commented text file, `skydive-for-all.conf`, in the data folder, with some settings more, such as the
apps it must never touch: [all the settings](docs/CONFIGURATION.md).

## Use it from your programs

While the app is open, its command line gives it tasks and reads how they ended:

```sh
skydive-for-all ctl task "add 125 and 375 in the calculator and tell me the result" --wait
skydive-for-all ctl status
skydive-for-all ctl stop
skydive-for-all ctl pause     # and ctl resume
```

On Windows the program is `skydive-for-all.exe`, in `%LOCALAPPDATA%\Programs\Skydive for All`. On a Mac it is
`/Applications/Skydive for All.app/Contents/MacOS/skydive-for-all`.

There is also a Python SDK:

```sh
pip install "git+https://github.com/Harold15000/skydive-for-all#subdirectory=sdk/python"
```

```python
from skydive_for_all import Skydive

app = Skydive()
answer = app.task("add 125 and 375 in the calculator and tell me the result", wait=True)
print(answer["result"]["note"])  # prints 500
```

## Which systems

| System | State |
| --- | --- |
| Windows 11 x64 | Works. Windows 10 is not tested |
| macOS 14 or later, on Apple silicon | Works. It is the newest of the three, and it is only tested on macOS 26. There is no version for Intel |
| Linux x64 with Hyprland | Works. Tested on Omarchy. With several monitors it needs Hyprland 0.42 or newer. The download needs glibc 2.39 or newer (Arch, Fedora 40, Ubuntu 24.04…) |
| Linux compositors based on wlroots, such as Sway | Screen, mouse and typing work. The talk key and Esc only work if your user can read `/dev/input` (group `input`), which also lets any other program of yours read the keyboard |
| GNOME and KDE on Linux | Do not work: they lack the protocols it needs |
| iPhone with iOS 18 or later | New: tried on the simulator, not yet on a real iPhone. You build it with your own Apple account: [how](docs/IPHONE.md) |

## If something does not work

- **“Add your OpenAI API key”:** paste it in the settings, under *Spending*.
- **It keeps asking for a permission that is on**, on a Mac: quit the app and open it again. It starts that permission over, so turn
  it on once more.
- **macOS asks again whether it may see the screen:** it does so from time to time with every app that looks at it. Choose *Allow*.
- **“OpenAI rejected the API key”:** put another one in the settings, under *Spending*.
- **“Your OpenAI account is out of credit”:** buy API credit on the
  [billing page](https://platform.openai.com/settings/organization/billing/overview). It is separate from ChatGPT.
- **It does not hear you:** check that the system lets desktop apps use the microphone, and that the right one is the default.
- **“No keyboard access”**, on Linux: the talk key needs Hyprland. The table above says what works elsewhere.
- **It gets names wrong:** add them in the settings, under *Voice*.

For anything else, [open an issue](https://github.com/Harold15000/skydive-for-all/issues). Look at your logs before you share
them, and never share your API key or the file `token`.

## Credits

Skydive for All adapts code and ideas from other open source projects. Their licence notices are in [NOTICE](NOTICE).

It is an independent project, not affiliated with OpenAI.

[MIT License](LICENSE)
