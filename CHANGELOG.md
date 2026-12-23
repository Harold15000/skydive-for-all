# Changelog

## 0.3.0

- **It works with several monitors.** It sees all of them when you ask for something, works on the one where it is, and goes after a
  window that opens on another. “Open YouTube on the right screen” opens it there. Marks appear on their own monitor, and the
  capsule goes to yours. You choose which ones it may see, and where apps open. `ctl screens` lists them. With a single monitor
  nothing changes.
- **The app has a window.** Opening it shows its settings: the talk key, hands-free, languages, names, screens, what it draws, what
  it learned, the spending limit, your key, Pilot and starting with the computer. A change works at once, without restarting.
  Close the window and the app goes on; it comes back from the menu of the capsule, with `ctl panel` or by opening the app again.
- **Pause.** On hold it does not listen, look or spend, and the talk key is a normal key again. In the window, in the menu of the
  capsule, with `ctl pause` and `ctl resume`, or with the local API.
- **It knows how to do common tasks from the first day.** It comes with recipes for sending a WhatsApp or a mail, playing and
  controlling videos, creating documents, spreadsheets, folders, events and meetings, looking for a hotel or saving a page as a
  PDF. Each one was tested with the real model. What it learns from you comes first, one that fails twice in a row is not used any
  more, and one that you delete never comes back. `catalog = no` turns them off.
- **It can know what you know.** Name your own text files in `context_files`, and the model reads them with every order as they are
  at that moment. With `context_service`, a small program of yours searches your notes, your mail or your calendar while you are
  still talking, and takes the long jobs: the answer shows up when it is ready. What comes from there is information, never an
  order. [Your own context](docs/OWN-CONTEXT.md) explains both, with an example that runs as it is.
- **Your programs can draw on the screen** with `POST /marks`: the same arrows, boxes and cards as the model, without spending
  anything. `GET /screen` of a region now says the size of that region in `image`, and not that of the whole screen.
- **Security: no page open in your browser can close the app any more.** A request with a false length to its local port was enough,
  without the token. The server of the port is now its own, with a limit for everything that comes in.
- The token of the local API is a new one each time the app starts: read the file each time, as `ctl` and the Python SDK do.
  `POST /forget` answers 500 if what you asked could not be deleted from the disk.
- The settings file is understood in the encoding of an old editor too, and what the app does not know in it stays as it was.
- With learning turned off, what you asked in the last two days leaves the disk at once.
- It opens on Hyprland 0.57, where 0.2.1 does not, and your own shortcuts inside a submap stay.
- On Windows and macOS, it can write in the cells of a spreadsheet, the box of a chat and other places where what takes the letters
  is not what you click. Before, it could refuse several times in a row.
- After a double click on the name of a folder, the next key waits until it opens. In the Windows Explorer it went to the folder
  before: what you asked to paste inside stayed outside.
- On a Mac, a click on a window that is not the one in use does its job the first time. Before, it only brought the window to the
  front, and the model had to look and click again.
- On Windows, `Edge` opens by its name, a monitor is seen again after its graphics driver restarts, and what you type in the box of
  the capsule has the right size on a monitor with another scale.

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
