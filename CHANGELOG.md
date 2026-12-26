# Changelog

## 0.5.0

- **It knows four more tasks from the start**, on the computer: a message on Instagram, one on Messenger, a post on X or Threads,
  and a search on Wallapop with its price and its order. They are proven with the real model on Linux, the one of Wallapop on its
  page and the others on a copy of theirs.
- **A message or a post that is for later, or that you will send yourself, is left written**, and one that you take back is not
  sent. When the app sees that you have said so, it does not give the model the steps that it came with, which send it. It does not
  see it always, nor does it wait until that time: then you press the button, or ask again. It is the model who decides, and it can
  get it wrong.
- **On an iPhone, it finds an app by what people call it**, such as Google Photos or Twitter, whatever is under its icon. The steps
  for thirty of the apps that people use most are written, but the app does not have them yet: they wait to be proven on a real
  iPhone, with `tools/catalog/phone.py`.
- **With those steps, an iPhone will go straight to a search, a chat, a route or a new post** in sixteen of those apps, with a
  link. Not before: it only opens one if the steps for what you ask have it and, in the last thing that you have said, you name the
  app and say what goes there. None of those links sends, calls or buys anything, and after one it looks at the screen before it
  touches it. None has been tried in its app yet. [Which ones](docs/IPHONE.md#each-time).
- **On an iPhone, the button that calls a car is yours**, in Uber, Cabify, Bolt and eight more, also when it only says *Confirm*.
  And in the settings of the app of the iPhone you can put another one off limits by its usual name too, such as *Google Photos*,
  whatever is under its icon.
- **A mark on the button of a row stays on it more often when you scroll** a list with the names at one side and the buttons at
  the other, such as a page of settings. In 0.4.0 it nearly always went to the button of another row, with its own still in view.
  It still can, above all if the page goes a whole row or more in one go, or if its own button goes out of view. In a page of
  products it happens less often too.
- **Dragging the window of a list still loses some of its marks**, about as many as in 0.4.0: one goes away, or ends up on another
  row. On Linux, with a spotlight on, it can happen also when you drag it slowly, and with the screen at 100 %.

## 0.4.0

- **A new look.** The capsule is now a drop of light on white paper, or on dark if your system is dark. With nothing to tell you
  it is only the drop, and it opens when there is something to say or when you point at it. Its light says what is going on: it
  breathes when it is ready, fills with your voice whenever the microphone is open, goes round while it thinks, presses when it
  acts, fills with light when it is done and nearly goes out when it fails. The settings have the same drop, their tabs at the side
  and one button that says what it does. What it draws is blue with a white edge; a colour that you had chosen stays. The icons are
  new on the three systems, and Pilot, the robot, has retired.
- **It can drive an iPhone**, new: tried on the simulator, not yet on a real iPhone. Say it to your Mac, with the phone on its
  cable, or to the iPhone itself, with an app of its own that goes away and works in the other apps without a cable or a computer.
  The Dynamic Island shows what it is doing, and a touch on it stops it. You can talk to it from the Action button, two taps on the
  back or Siri without opening it, and connect it to an agent of your own. It does not touch password fields, nor the banks, the
  wallets and the password managers that it knows, and the button that pays is yours: it knows it by its words, in six languages, or
  by its price. [Drive an iPhone](docs/IPHONE.md).
- **Tasks end sooner.** The app says that it is done as soon as the screen answers to the last command, and checks the result
  behind you. If something is missing, it fixes it or tells you. If you have gone on with something else, it touches nothing. Where
  it could not know that, as with an iPhone driven from a computer, it says it a little later and only tells you what is missing.
  The app of the iPhone says it once it has checked. In 20 everyday tasks on Windows, half took 3.5 s or less, against 4.9 s with
  0.3.0.
- **On Windows and on a Mac, it opens a menu and picks from it in one go**, when it knows the name of the entry. It types three
  times as fast, wherever we have seen every letter arrive, and it fills in a whole form with a single look at the screen.
- **On Linux, everything it types gets to Chrome, Chromium and the apps made with them.** In their Wayland windows, accented
  letters, `ñ`, `¿`, `«` and emojis were lost or came out as something else.
- **It draws much more on the screen.** Freehand strokes, figures, arrows with bends, and text where you need it, in any colour,
  width and size, filled or not. Drawings can move, darken everything but one area or magnify it.
- **What it draws stays on its place** when you scroll the page or move the window, and it follows something that moves in a video
  or a game. In a list, a mark goes with its row, and if the app does not find its place any more, it goes away. With the screen at
  150 % or more, a mark in a list can still go away when the window is dragged, or end up on the same button of another row when
  the list jumps. It is done by comparing images on your computer: nothing more is sent anywhere.
- **You draw too.** Go round something with the mouse while you talk, and say “what is this?” or “highlight this”. Not on Sway.
- **You change how it draws by asking for it**: “lines in red, and thicker”, “leave them for longer”, “as they were”. By voice it
  never touches your key, your spending limit or an address. Your programs can read where the marks that they drew are now, with
  `GET /marks`.
- **After “done”, the computer is yours.** What it does to put something right stops as soon as you move the mouse or type, and it
  does not send, click or drag again what it had already sent: if it may be missing, it tells you. Taking the mouse while it draws
  stops the task.
- It waits until a page has finished loading, knows what day and time it is, and looks again before clicking when the answer took
  long, when the target changed or when a list moved.
- `screens = all, -ID` leaves a screen out also with a long dash or with the name that you know it by, and a list that the app does
  not understand leaves every screen out. `budget_usd` also counts the replies that are cut or that fail, and an answer that never
  ends is cut.
- **The spending limit stops the voice too.** Once it was reached, hands-free went on sending what it heard, and that costs money.
  What is spent after a power cut counts as well.
- **It leaves the same password managers alone on the three systems.** On a Mac it acted on KeePassXC, Proton Pass, NordPass, Enpass
  and Keeper, and on Linux, on KeePass, NordPass, Enpass and Keeper.
- **The capsule steps aside** for a click on what is under it: now on a Mac too, and also when the app is guiding you and the click
  is yours. On Linux, a word as long as a page does not freeze it any more.
- On a Mac, a click waits for the menu that Esc or the click before it has closed. macOS does not make the app sleep while it is
  open; the Mac itself sleeps as always.
- Building it needs Rust 1.88.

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
