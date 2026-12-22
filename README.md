<p align="center">
  <img src="assets/banner.png" alt="Skydive for All: say what you want to do. Windows and Linux (Hyprland)." width="860">
</p>

<p align="center">
  <a href="https://github.com/Harold15000/skydive-for-all/releases/latest"><b>Download</b></a> ·
  <a href="#install">Install</a> ·
  <a href="docs/CONFIGURATION.md">Settings</a> ·
  <a href="sdk/python/README.md">Python SDK</a> ·
  <a href="docs/BUILDING.md">Build it</a>
</p>

<p align="center">
  <a href="https://github.com/Harold15000/skydive-for-all/actions/workflows/ci.yml"><img src="https://github.com/Harold15000/skydive-for-all/actions/workflows/ci.yml/badge.svg" alt="Tests"></a>
</p>

Hold a key, say what you want, and Skydive for All does it on your own desktop: it looks at the screen, clicks, types and
opens apps. It starts **while you are still talking**, and it works with the apps you already have. Tested in English and in
Spanish.

<p align="center">
  <img src="docs/images/demo.webp" alt="The capsule while somebody says “add 125 and 375 in the calculator and tell me the result”. It starts before the sentence ends, and then shows the answer: 500." width="860">
</p>

> [!WARNING]
> **It really uses your mouse and keyboard, and it does not ask before each action.** It can send, buy or delete if that is
> what it understood. Stay in front of the screen, and press **Esc** or move the mouse to stop it. This is an early version.

## Install

You need Windows 11 or Linux with [Hyprland](https://hypr.land), both x64, and an
[OpenAI API key](https://platform.openai.com/api-keys) with credit. A ChatGPT subscription does not include API use.

### Windows

1. Download [`skydive-for-all-windows-x64.zip`](https://github.com/Harold15000/skydive-for-all/releases/latest/download/skydive-for-all-windows-x64.zip) and extract it.
2. Double-click `Install.cmd` and paste your key when it asks.
3. Open **Skydive for All** from the Start menu.

It installs for your user only, without administrator rights. The files are not signed, so Windows may warn you: choose
*Run*, or *More info → Run anyway*, or [build it yourself](docs/BUILDING.md).

### Linux

```sh
curl -LO \
  https://github.com/Harold15000/skydive-for-all/releases/latest/download/skydive-for-all-linux-x64.tar.gz
tar -xzf skydive-for-all-linux-x64.tar.gz
./skydive-for-all-*/install.sh
```

Then open **Skydive for All** from your launcher. Voice needs `pw-record` (PipeWire) or `parecord` (PulseAudio).

To check a download, compare it with `SHA256SUMS` in the [release](https://github.com/Harold15000/skydive-for-all/releases/latest).
To update, quit the app and run the installer of the new version. Your settings stay. To remove it, see
[Uninstall](packaging/README.md#uninstall).

## Use

A small capsule at the top of the screen tells you what it is doing.

| To | Do this |
| --- | --- |
| Talk | Hold **Right Ctrl**, speak and release it |
| Talk hands-free | Tap **Right Ctrl** twice; twice again to turn it off |
| Stop it and take over | Press **Esc**, or just use the mouse or the keyboard |
| Let it continue | Click the capsule and choose *Resume*, or say something new |
| Type instead of talking | Click the capsule and choose *Type a task…* |

Good first tasks: “add 125 and 375 in the calculator and tell me the result”, “search Wikipedia for the Apollo program and
tell me when it ended”, “create a folder called Holidays in Documents”.

### Pilot

The face in the capsule is Pilot. Its eyes tell you what is going on, so you do not have to read anything.

<p align="center"><img src="docs/images/pilot.png" alt="Pilot when it is ready, listening, thinking, checking, done, failed and paused." width="860"></p>

If you do not want it moving, or do not want it at all, choose *Companion* in the menu, or set `companion` to `still` or `no`
in the [settings](docs/CONFIGURATION.md).

## What it can do

- **Start early.** Your words are transcribed as you say them, and safe steps such as opening an app or clicking begin
  before you finish. What cannot be undone waits for the whole sentence.
- **Check before it acts.** Each click is compared with the newest image of the screen. If the target moved or another window
  came up, it looks again instead of clicking blindly. A video playing behind does not confuse it.
- **Learn.** After a long task it writes down the short way to do it, and uses that next time. You can read, edit or turn
  off [what it learned](docs/CONFIGURATION.md#the-other-files-of-the-data-folder).
- **Stay in your budget.** It stops for good at 5 USD in total, by its own estimate, until you raise `budget_usd` in the settings.
- **Take orders from your programs**, with a [command line](#use-it-from-your-programs), a [local API](docs/LOCAL-API.md) and a
  [Python SDK](sdk/python/README.md).

## How fast, how good, how much

Measured on 21 December 2026 with GPT-6.1 Terra on its fast tier. The tasks were everyday ones, on the web, with files, in apps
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

**What leaves your computer.** While a task runs, OpenAI receives images of the monitor where the pointer is, your words,
and what the app has learned that applies. While you hold the talk key it also receives your voice; in hands-free mode, the
microphone stays open until you turn it off. The requests to the model ask OpenAI not to store them. There is no other server,
no telemetry and no automatic update.

**What stays.** Your API key, your settings and what it learned are in one folder. Logs have times, sizes and fixed names, never
what you say, type or see. On Windows the API key is encrypted for your user; on Linux it is a file that only your user can read.

**What it refuses.** It does not act on password managers, sign-in windows or a locked session, nor on the apps and shortcuts
that you [block](docs/CONFIGURATION.md#safety). On Windows it does not click or type in the fields that Windows marks as passwords.
**On Linux it cannot tell a password field from any other**, so it relies on the model, which is told never to enter passwords.

**What to keep in mind.** The model can make mistakes, and text on the screen could try to mislead it. Close what you would
not show to somebody else, and do not leave it alone with accounts that matter.

## Settings

They are in one commented text file, `skydive-for-all.conf`, in the data folder. The ones people change most:

```ini
language = es           # the capsule in Spanish; auto follows the system
words = Ágora, Pixel    # names the voice should recognize
talk_key = f13          # instead of Right Ctrl
budget_usd = 20         # the most it spends in total, over all tasks
max_steps = 40          # stop long tasks; 0 is no limit
blocked_apps = whatsapp # apps it must never touch
```

[All the settings](docs/CONFIGURATION.md)

## Use it from your programs

While the app is open, its command line gives it tasks and reads how they ended:

```sh
skydive-for-all ctl task "add 125 and 375 in the calculator and tell me the result" --wait
skydive-for-all ctl status
skydive-for-all ctl stop
```

On Windows the program is `skydive-for-all.exe`, in `%LOCALAPPDATA%\Programs\Skydive for All`.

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
| Linux x64 with Hyprland | Works. Tested on Omarchy. The download needs glibc 2.39 or newer (Arch, Fedora 40, Ubuntu 24.04…) |
| Linux compositors based on wlroots, such as Sway | Screen, mouse and typing work. The talk key and Esc only work if your user can read `/dev/input` (group `input`), which also lets any other program of yours read the keyboard |
| GNOME and KDE on Linux | Do not work: they lack the protocols it needs |
| macOS | The code is here and compiles, but it has never been run, and there is no download. On a Mac, use [Open Voice Cursor](https://github.com/voice-cursor/open-voice-cursor) |

## If something does not work

- **“Add your OpenAI API key”:** run the installer again. It asks for the key when there is none.
- **“OpenAI rejected the API key”:** delete the file `key.dpapi` (Windows) or `key.txt` (Linux) from the
  [data folder](docs/CONFIGURATION.md), and run the installer again to enter another one.
- **“Your OpenAI account is out of credit”:** buy API credit on the
  [billing page](https://platform.openai.com/settings/organization/billing/overview). It is separate from ChatGPT.
- **It does not hear you:** check that the system lets desktop apps use the microphone, and that the right one is the default.
- **“No keyboard access”**, on Linux: the talk key needs Hyprland. The table above says what works elsewhere.
- **It gets names wrong:** add them to the `words` setting.

For anything else, [open an issue](https://github.com/Harold15000/skydive-for-all/issues). Look at your logs before you share
them, and never share your API key or the file `token`.

## Credits

Skydive for All is a port to Rust, for Windows and Linux, of
[Open Voice Cursor](https://github.com/voice-cursor/open-voice-cursor), by WithAlign AI: its task loop, its command language,
its safety rules and its voice engine come from there. The Windows side builds on
[Freefall](https://github.com/walidboulanouar/freefall). Thank you to both. Their notices are in [NOTICE](NOTICE).

It is an independent project, not affiliated with OpenAI.

[MIT License](LICENSE)
