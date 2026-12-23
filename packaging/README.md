# Skydive for All

Talk, and it uses your desktop. Instructions, settings and source code: https://github.com/Harold15000/skydive-for-all

**It moves your mouse and types on your keyboard, and nobody asks you to confirm each action.** Press Esc, or just move the
mouse, to stop it. While it guides you step by step, only Esc does. It sends images of your screen and your voice to OpenAI
while you use it.

## Install

You need an OpenAI API key with credit: https://platform.openai.com/api-keys

- **Windows:** extract the whole ZIP and double-click `Install.cmd`. No administrator rights are needed.
- **macOS (Apple silicon):** run `./install.sh` in Terminal. Then open the app and turn on the two permissions it asks for.
- **Linux (Hyprland):** run `./install.sh` in a terminal.

The installer asks for the key. You can also write it later in the settings of the app. To update, quit the app and run the
installer again.

## Use

Open Skydive for All from your apps. Hold **Right Ctrl** (on a Mac, **Right Command**), say what you want and release it.
Double-tap that key for hands-free. Click the capsule at the top of the screen for the menu.

Its settings open with it: the talk key, your languages, what it has learned, how much it can spend and a button to pause it.
You can close that window, and the app goes on.

## Uninstall

If you turned on “Open when the computer starts” in its settings, turn it off. Then quit the app and delete:

- **Windows:** the folder `%LOCALAPPDATA%\Programs\Skydive for All` and the shortcut in the Start menu.
- **macOS:** `Skydive for All` in Applications, and the folder `~/.local/share/skydive-for-all`.
- **Linux:** `~/.local/bin/skydive-for-all`, `~/.local/share/applications/skydive-for-all.desktop` and the folder
  `~/.local/share/skydive-for-all`.

Your key, your settings and what it learned are inside those folders.
