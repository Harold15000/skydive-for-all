# Skydive for All

Talk, and it uses your desktop. Instructions, settings and source code: https://github.com/Harold15000/skydive-for-all

**It moves your mouse and types on your keyboard, and nobody asks you to confirm each action.** Press Esc, or just move the
mouse, to stop it. It sends images of your screen and your voice to OpenAI while you use it.

## Install

You need an OpenAI API key with credit: https://platform.openai.com/api-keys

- **Windows:** extract the whole ZIP and double-click `Install.cmd`. No administrator rights are needed.
- **macOS (Apple silicon):** run `./install.sh` in Terminal. Then open the app, turn on the two permissions it asks for in System
  Settings, Privacy & Security, and open it again.
- **Linux (Hyprland):** run `./install.sh` in a terminal.

The installer asks for the key. Run it again to add the key later, or to update (quit the app first).

## Use

Open Skydive for All from your apps. Hold **Right Ctrl** (on a Mac, **Right Command**), say what you want and release it.
Double-tap that key for hands-free. Click the capsule at the top of the screen for the menu.

## Uninstall

Quit the app and delete:

- **Windows:** the folder `%LOCALAPPDATA%\Programs\Skydive for All` and the shortcut in the Start menu.
- **macOS:** `Skydive for All` in Applications, and the folder `~/.local/share/skydive-for-all`.
- **Linux:** `~/.local/bin/skydive-for-all`, `~/.local/share/applications/skydive-for-all.desktop` and the folder
  `~/.local/share/skydive-for-all`.

Your key, your settings and what it learned are inside those folders.
