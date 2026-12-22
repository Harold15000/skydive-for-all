# Changelog

## 0.2.1

- **It keeps the thread between orders.** A new order starts with what you asked before and how it ended, so “now the next
  one” works however long the last task was, and also after you close the app. Until now, one long task was enough to push the
  first words out, and what it had noted was lost when the task ended. It lasts two days, in a file that only your user can
  read; `ctl conversation` shows it and `ctl forget` deletes it.
- A long task no longer loses its first instruction, nor what was asked before it.
- On a Mac, the talk key can also be the right Option or the right Control: `talk_key` in the settings.
- When the OpenAI account has no credit left, it says so. It said that it could not read the answer.

## 0.2.0

- **macOS**, on Apple silicon, with an installer of its own. The talk key is the right ⌘.
- **It draws on the screen**, on the three systems: it points, circles, underlines, and leaves arrows and notes on top of any app.
- **It guides you.** It marks one step, waits for you to do it, with a click or with the keyboard, and marks the next. Over the
  playhead of a music or video editor, each word lights up in time.
- “Here”, “there” and “this” mean the place where the pointer was while you said it.
- The settings file only offers what each system has.
- Clearer texts in the Spanish capsule.

## 0.1.0

First public version.

- Voice with Right Ctrl held, or hands-free, on Windows and Linux (Hyprland). It starts to act before the sentence ends.
- The capsule, with Pilot, its companion, in English and Spanish.
- It checks the screen before each action, and stops when you press Esc or use the mouse or the keyboard.
- It learns recipes from finished tasks, and has a spending limit.
- Local API, command line and Python SDK.
- Installers for the current user.
