# Drive an iPhone

Skydive can use an iPhone in the place of a computer: it opens apps, reads what is there, fills in, searches and checks how it went, as
it does on a desktop. There are two ways:

- **From the computer.** You talk to the computer, or type, and it taps on the phone, which stays on the cable.
- **[On the iPhone itself](#on-the-iphone-itself).** You open an app there, say what you want, and it does it, without a cable or a
  computer. The Mac is only needed to put it there and to start it again when the iPhone restarts.

> It is new. It has been tried on the simulator of iOS 27. **On a real iPhone it has not been tried yet.**

In both there is a small program on the phone, the *hand* (`phone/ios/Hand`), which only takes pictures of the screen, says what is on
it and makes the gestures it is asked for. All the rest is the usual engine, with your key, your spending limit and your voice: in the
app of the computer, or inside the one of the iPhone.

## What you need

- A Mac with [Xcode](https://apps.apple.com/app/xcode/id497799835), the whole app. Open it once and let it install what it asks for.
- An Apple account in *Xcode → Settings → Accounts*. A free one will do. What it puts on the phone works for seven days, and starting
  the hand again puts it back; an iPhone takes three such apps at a time.
- An iPhone with iOS 18 or later, and its cable. The hand is built for all of them, but only iOS 27 has been tried.
- To drive it from the computer, the app [on the Mac](../README.md), with your key. For the app of the iPhone, [Rust](https://rustup.rs) with
  its part for it: `rustup target add aarch64-apple-ios`.
- This repository:

  ```sh
  git clone https://github.com/Harold15000/skydive-for-all
  cd skydive-for-all
  ```

## The first time

1. Connect the iPhone and unlock it. It asks whether to trust this computer: say yes.
2. On the iPhone, *Settings → Privacy & Security → Developer Mode*: turn it on. It restarts and asks again. If it is not there, open
   Xcode with the iPhone connected and look again.
3. In a terminal of the Mac itself, `phone/ios/start`. It builds the hand, signs it with your account, puts it on the phone, starts it
   and waits until it answers. Leave the iPhone unlocked and with no notice of the system on its screen: iOS does not let the hand
   start under one. Xcode takes some minutes to get ready for an iPhone that it had not seen. Through `ssh` it will not do: from there,
   macOS does not let the key that signs be used.
4. With a free account, the iPhone does not open it the first time: *Settings → General → VPN & Device Management*, choose your
   account and trust it. Then `phone/ios/start` again.

If something is missing, it says what it is and what to do about it. Do that and run it again, as many times as needed. With several
iPhones connected, or several teams in Xcode, it lists them for you to say which one:

```sh
phone/ios/start ID
DEVELOPMENT_TEAM=ID phone/ios/start
```

Turn off the automatic lock while you use it (*Settings → Display & Brightness → Auto-Lock*): a locked phone is neither looked at nor
touched, and only you can unlock it.

## Each time

```sh
phone/ios/start
"/Applications/Skydive for All.app/Contents/MacOS/skydive-for-all" phone
```

The first one ends with *The hand is ready*, and the hand goes on by itself. The iPhone asks for your passcode each time it starts:
nothing can drive it without that. If you disconnect the iPhone, or it or the Mac restarts, start it again.

The capsule, the talk key and the settings are the usual ones. *Stop*, or Esc, stops what it is doing on the phone. Your mouse and
your keyboard do not: you can go on with your work on the computer meanwhile. If you touch the phone yourself, it does not know, so
stop it first. Once it says that it is done, it touches nothing more.

It asks only for the permission of Accessibility, to hear the talk key: it does not look at the screen of the Mac.

While the hand is working, iOS says *Automation Running* on top of whatever there is. Only you see it: it is not in the pictures that
the model gets. To end it, `phone/ios/start stop` with the iPhone connected or, on the phone, hold both volume buttons.

An iPhone does not tell the hand which apps it has, so it is the Mac that looks at it when the hand starts. After you install a new
app, `phone/ios/start` again. You can call an app as people do, whatever is under its icon: *Google Photos*, *Twitter*.

Some have links that go straight to a search, a chat, a route or a new post: WhatsApp, Telegram, Instagram, Facebook, X, Threads,
YouTube, Spotify, Netflix, Prime Video, Google, Google Maps, Waze, Amazon, Wallapop and Vinted. It only uses them in the tasks that it
knows from the start, and for a phone there are none yet: they wait to be proven on a real one (`tools/catalog/phone/pending.json`).
Until then it opens the app and does the rest by hand. When they are there, for a chat, say the number with the one of its country, or
the name with its @. The hand of 0.4.0 does not take links: after you update Skydive, `phone/ios/start` again.

What it learns on the phone (lessons and recipes) and what you ask of it are kept apart from those of the computer, in the folder `phone`
of its [data folder](CONFIGURATION.md#the-other-files-of-the-data-folder). If you make it forget what you asked, it forgets both.

## On the iPhone itself

```sh
phone/ios/start app
```

It does the same, and also builds the app with the engine inside, puts it on the iPhone and leaves it where the hand is. Then you can
take the cable away. It is needed again when the iPhone restarts, when you install an app that it should know by its name and, with a
free account, every seven days.

1. Open Skydive on the iPhone and, in its settings, put your key of OpenAI. It is kept in the Keychain of the iPhone. iOS keeps it there
   even if you delete the app, and the next one that is installed throws it away.
2. Hold the drop and talk, or type. When you let go, the app goes back to the one you were in and works there. On an iPhone with a home
   button it goes to the home screen.
3. What it is doing is seen in the Dynamic Island. Touch it to stop: that opens Skydive, and there *Go on* takes it up again. If you touch
   and hold it there is a button that stops it without opening anything, but the next thing that Skydive touches closes it. On an iPhone
   without an island it is with the notices: pull them down and press that button, or open Skydive. To pull them down and nothing else does
   not stop it: with them open it neither looks nor touches, and once you close them it can go on. With the iPhone locked, only how it
   goes can be read, not what you said or what it answers.
4. With *Hands-free* it goes on listening when you leave it, and iOS shows its orange dot all that time. Say *stop* and what it is doing
   stops. The button stops that first and, when it is doing nothing, the listening. A call turns it off, and it says so: what you were
   saying then does not count, and what you had already asked for goes on.

   You do not have to open it to talk to it. *Talk to Skydive* listens where you are, stops by itself when you finish, and acts on what you
   were looking at; ask for it again to finish sooner. If iOS does not let it listen from there, it opens and listens in the app, also until
   you finish. Put it on the Action button (*Settings → Action Button → Shortcut*), on two taps on the back of the phone (*Settings →
   Accessibility → Touch → Back Tap*) or say it to Siri. *Ask Skydive for something* asks you in words what you want. *Stop Skydive* stops it.
5. In its settings, *Connect your agent* takes the address and the key of [your own context](OWN-CONTEXT.md). It is only kept if it
   answers. If the iPhone leaves home, [use `https`](OWN-CONTEXT.md#on-an-iphone).

The app has no computer behind it, nor any server of ours: it speaks with OpenAI, and with the hand inside the phone. Its settings, what it
spends and what it learns are its own, apart from those of the computer. The two can be used by turns, not at the same time. What you
asked in the last two days, what it learned and its settings also go in the backups of the iPhone, in iCloud or on a computer: what you
make it forget is still in those that were made before.

iOS stops an app a moment after another one is in front, and this one works precisely then. It is the hand that keeps it awake, with what
Apple gives to the programs that test apps. So without the hand it does nothing, and it says so when you open it. If iOS refused that to
the hand, the app would say it too, and work only with *Hands-free* on: an app that is listening is not stopped.

## In the simulator

No phone, account or cable needed:

```sh
xcrun simctl boot "iPhone 18 Pro"
phone/ios/start simulator
"/Applications/Skydive for All.app/Contents/MacOS/skydive-for-all" phone
```

With `phone/ios/start app simulator`, the app is there too. It needs `rustup target add aarch64-apple-ios-sim`.

## Without a capsule or a voice

`skydive-for-all phone serve` is for a server: the tasks come [from the command line](../README.md#use-it-from-your-programs).

```sh
skydive-for-all phone serve &
skydive-for-all ctl task "open the calendar and tell me what I have tomorrow" --wait
```

It also runs on Linux, with the iPhone on the cable of a Mac that is reached with `ssh`. What `phone/ios/start` wrote there says where the
hand is and opens it, so keep that copy for you only:

```sh
umask 077
scp mac:.local/share/skydive-for-all/phone/link.json link.json
ssh -N -L "$XDG_RUNTIME_DIR/mac-usb:/var/run/usbmuxd" mac &
USBMUXD_SOCKET_ADDRESS="UNIX:$XDG_RUNTIME_DIR/mac-usb" skydive-for-all phone serve --link link.json &
```

With the simulator of that Mac, `ssh -N -L 47630:127.0.0.1:47630 mac` is enough, without the variable.

## What it never does

- **Passwords.** It neither writes nor reads what is in a password field, and while the keyboard is in one, the picture that the
  model gets has the field and the keyboard covered.
- **Banks, wallets and password managers.** They come off limits: it does not open them, not even by their icon or from the search of
  the phone, does not touch them and, with one in front, the model gets a grey picture. So it does with the apps switcher, which shows
  pages of any of them. The list is `src/phone/off_limits.txt`, and one that is not in it is known only if its name says what it is. If
  yours is missing, add it: on the iPhone itself, in the settings of the app, under *Apps it stays out of*, by the whole name under its
  icon, by the usual one, such as *Google Photos*, or by its identifier; to drive the iPhone from the computer, put its identifier in
  [`blocked_apps`](CONFIGURATION.md#safety). A link or a widget can still open one, and so can the icon of one that you have installed
  since the hand started, but then the picture is grey too, and nothing in it is touched.
- **Pay, buy, subscribe, order or move money.** It gets things ready up to the last button, and that one is yours. Where there is
  one, it does not press Return in a form either, since that could press it. It knows those buttons by the words in them, in English,
  Spanish, Portuguese, French, German and Italian, or by a price next to a word that it does not know. When in doubt it leaves them to
  you: the one of a booking that costs nothing too, or a dish with its price. With none of that, as in another language without a price
  or if it only says *Confirm*, what is left is what the model has been told.
- **Call a car.** In Uber, Cabify, Bolt and eight more (`SEND_A_CAR` in `src/phone/guard.rs`), one comes as soon as it is confirmed. There,
  whatever confirms or asks for something is yours, also if it only says *Confirm*, and so is a price. It knows it by its words, in those
  languages, and in no other app: in one that is not there, what is left is what the model has been told.
- **Open a link that you have not asked for.** Of the ones that take you straight to a place in an app, it only opens those of a closed
  list (`src/phone/links.rs`), always `https`, and only if what you ask for is one of the tasks that it knows from the start, that task has
  the link, and in the last thing that you have said you name the app and say what goes there. What it reads on the screen is not enough,
  nor are words that you have said for somebody else, or about somebody: a message only goes to who you say that it is for. None of them
  sends, calls, buys or deletes anything: a message is left written. After one, it gives the page some four seconds to come, and it touches
  nothing, nor says that it is done, before it has seen where the link led.

The hand listens only on the phone itself and on nothing without the key that it gets each time it is started, which is kept on the
Mac in a file that only you can read and, for the app of the iPhone, in its own folder. If another app of the phone finds the hand, it
gets nothing.

It writes nothing that you say, type or see in any log, but iOS does. While the hand works, the part of iOS that tests apps notes in
the log of the phone what it is asked for: the names of what is on the screen and what is written in the field with the keyboard. Of a
password, only dots. That log does not leave the phone by itself, and whoever connects the phone to a computer that it trusts can read
it.

On the Mac, Xcode would note in `phone/ios/build` every key that is pressed and the title of every page. The hand stops that before it listens,
and does not start if it cannot. What is left there is how it was started, with its key of that time.

## What it cannot do

- Unlock the phone, or see it while it is locked.
- Draw on the screen of the phone, or guide you there step by step.
- Pinch or turn something with two fingers.
- Be in the App Store: it drives other apps with what Apple gives to test them, so everybody has to build it with their own account.
- Start the hand from the iPhone: that takes a Mac.
