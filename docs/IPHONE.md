# Drive an iPhone

The app can use an iPhone in the place of the computer it runs on. You talk to the computer, or type, and it taps on the phone: it
opens apps, reads what is there, fills in, searches and checks how it went, as it does on a desktop. The phone stays on the cable.

> It is new. It has been tried on the simulator of iOS 27. **On a real iPhone it has not been tried yet.**

There are two parts. On the phone there is a small program, the *hand* (`phone/ios`), which only takes pictures of the screen, says
what is on it and makes the gestures it is asked for. All the rest is the usual app, with your key, your spending limit and your
voice, on the computer.

## What you need

- A Mac with [Xcode](https://apps.apple.com/app/xcode/id497799835), the whole app. Open it once and let it install what it asks for.
- An Apple account in *Xcode → Settings → Accounts*. A free one will do. What it puts on the phone works for seven days, and starting
  the hand again puts it back; an iPhone takes three such apps at a time.
- An iPhone with iOS 18 or later, and its cable. The hand is built for all of them, but only iOS 27 has been tried.
- The app [on the Mac](../README.md), with your key, and this repository:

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
stop it first.

It asks only for the permission of Accessibility, to hear the talk key: it does not look at the screen of the Mac.

While the hand is working, iOS says *Automation Running* on top of whatever there is. Only you see it: it is not in the pictures that
the model gets. To end it, `phone/ios/start stop` or, on the phone, hold both volume buttons.

An iPhone does not tell the hand which apps it has, so it is the Mac that looks at it when the hand starts. After you install a new
app, `phone/ios/start` again.

What it learns on the phone (lessons and recipes) is kept apart from what it learns on the computer, in the folder `phone` of its
[data folder](CONFIGURATION.md).

## In the simulator

No phone, account or cable needed:

```sh
xcrun simctl boot "iPhone 18 Pro"
phone/ios/start simulator
"/Applications/Skydive for All.app/Contents/MacOS/skydive-for-all" phone
```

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
- **Banks, wallets and password managers.** They come off limits: it does not open them, by their icon either, does not touch them
  and, with one in front, the model gets a grey picture. So it does with the apps switcher, which shows pages of any of them. The list is
  `src/phone/off_limits.txt`, and those that are not in it go by their name. To add one, put its identifier in
  [`blocked_apps`](CONFIGURATION.md).
- **Pay, buy, subscribe, order or move money.** It gets things ready up to the last button, and that one is yours. Where there is
  one, it does not press Return in a form either, since that could press it. It knows those buttons by the words in them, in English,
  Spanish, Portuguese, French, German and Italian. When in doubt it leaves them to you: the one of a booking that costs nothing too.
  In another language, or if it only says *Confirm*, what is left is what the model has been told.

The hand listens only on the phone itself and on nothing without the key that it gets each time it is started, which is kept on the
Mac in a file that only you can read. If another app of the phone finds it, it gets nothing.

It writes nothing of yours in any log, but iOS does. While the hand works, the part of iOS that tests apps notes in the log of the phone
what it is asked for: the names of what is on the screen and what is written in the field with the keyboard. Of a password, only dots.
That log does not leave the phone by itself, and whoever connects the phone to a computer that it trusts can read it.

On the Mac, Xcode would note in `phone/ios/build` every key that is pressed and the title of every page. The hand stops that before it listens,
and does not start if it cannot. What is left there is how it was started, with its key of that time.

## What it cannot do

- Unlock the phone, or see it while it is locked.
- Draw on the screen of the phone, or guide you there step by step.
- Pinch or turn something with two fingers.
- Be in the App Store: it drives other apps with what Apple gives to test them, so everybody has to build it with their own account.
