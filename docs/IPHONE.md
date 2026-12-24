# Drive an iPhone

The app can use an iPhone in the place of the computer it runs on. You talk to the computer, or type, and it taps on the phone: it
opens apps, reads what is there, fills in, searches and checks how it went, as it does on a desktop. The phone stays on the cable.

> It is new. It has been tried on the simulator of iOS 27. **On a real iPhone it has not been tried yet.**

There are two parts. On the phone there is a small program, the *hand* (`phone/ios`), which only takes pictures of the screen, says
what is on it and makes the gestures it is asked for. All the rest is the usual app, with your key, your spending limit and your
voice, on the computer.

## What you need

- A Mac with [Xcode](https://apps.apple.com/app/xcode/id497799835), the whole app. Open it once and let it install what it asks for.
- An Apple account in *Xcode → Settings → Accounts*. A free one will do: what it puts on the phone works for seven days, and starting
  the hand again puts it back.
- An iPhone with iOS 18 or later, and its cable.
- The app [on the Mac](../README.md), with your key, and this repository:

  ```sh
  git clone https://github.com/Harold15000/skydive-for-all
  cd skydive-for-all
  ```

## The first time

1. Connect the iPhone and unlock it. It asks whether to trust this computer: say yes.
2. On the iPhone, *Settings → Privacy & Security → Developer Mode*: turn it on. It restarts and asks again.
3. On the Mac, `phone/ios/start`. It builds the hand, signs it with your account, puts it on the phone and starts it.
4. With a free account, the iPhone does not open it the first time: *Settings → General → VPN & Device Management*, choose your
   account and trust it. Then `phone/ios/start` again.

Turn off the automatic lock while you use it (*Settings → Display & Brightness → Auto-Lock*): a locked phone is neither looked at nor
touched, and only you can unlock it.

## Each time

```sh
phone/ios/start
"/Applications/Skydive for All.app/Contents/MacOS/skydive-for-all" phone
```

The capsule, the talk key and the settings are the usual ones. *Stop*, or Esc, stops what it is doing on the phone. Your mouse and
your keyboard do not: you can go on with your work on the computer meanwhile. If you touch the phone yourself, it does not know, so
stop it first.

It asks only for the permission of Accessibility, to hear the talk key: it does not look at the screen of the Mac.

`phone/ios/start stop` ends the hand. On the phone, pressing both volume buttons does it too.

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

It also runs on Linux, with a hand that is reached by a tunnel: `--link` says where it is, in a file like the one that
`phone/ios/start` writes.

## What it never does

- **Passwords.** It neither writes nor reads what is in a password field, and while the keyboard is in one, the picture that the
  model gets has the field and the keyboard covered.
- **Banks, wallets and password managers.** They come off limits: it does not open them, does not touch them and, with one in front,
  the model gets a grey picture. The list is `src/phone/off_limits.txt`, and those that are not in it go by their name. To add
  one, put its identifier in [`blocked_apps`](CONFIGURATION.md).
- **Pay, buy, subscribe or move money.** It gets things ready up to the last button, and that one is yours. It knows those buttons by
  what they say, in English, Spanish, Portuguese, French, German and Italian: in another language, or if an app calls it
  something else, what is left is what the model has been told.

The hand listens only on the phone itself and on nothing without the key that it gets each time it is started, which is kept on the
Mac in a file that only you can read. If another app of the phone finds it, it gets nothing.

## What it cannot do

- Unlock the phone, or see it while it is locked.
- Draw on the screen of the phone, or guide you there step by step.
- Pinch or turn something with two fingers.
- Be in the App Store: it drives other apps with what Apple gives to test them, so everybody has to build it with their own account.
