# Build and test

One Rust program per system. The only C code is the cryptography of [`ring`](https://github.com/briansmith/ring), so you also
need a C compiler.

## Linux

```sh
git clone https://github.com/Harold15000/skydive-for-all
cd skydive-for-all
cargo build --release --locked
./target/release/skydive-for-all
```

With no key in the data folder, the app also reads `OPENAI_API_KEY`.

## Windows

Build it from Linux or WSL, as the releases are built:

```sh
sudo apt install gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64
rustup target add x86_64-pc-windows-gnu
cargo build --release --locked --target x86_64-pc-windows-gnu
```

## macOS

You need the command line tools of Xcode (`xcode-select --install`):

```sh
cargo fetch --locked
python3 tools/release.py OUT
tar -xzf OUT/skydive-for-all-macos-arm64.tar.gz
./skydive-for-all-*/install.sh
```

Install it to try it, instead of starting the program from the terminal: macOS gives the permissions to the app, by its signature.

## Tests

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
python3 packaging/test_installers.py
python3 tools/test_documents.py
python3 tools/test_first_line.py
python3 tools/catalog/test_prove.py
python3 tools/catalog/test_phone.py
(cd sdk/python && python3 -m unittest discover -s tests)
```

They need no key, spend nothing and do not touch the desktop. A few use the fonts of the system. The tests of the Windows
installer also run under WSL, in a temporary folder; those of the macOS installer, on a Mac with the app closed.

To try the whole app without spending, set `model = simulated` in the settings: it runs the commands of `script.txt`, with
`---` between one answer of the model and the next.

```text
open_app Calculator
wait 2000
---
wait 2000
---
type 125+375
key return
---
answer 500
```

`wait` ends as soon as the screen changes. A real model takes longer to answer than a script, so give a new window time to
be ready.

## A release

If the instructions of the model have changed, see first that they are not slower. `tools/first_line.py` measures the final
text of each system with several first lines, and with `--write` it puts a quick one. It costs about 0.30 USD:

```sh
python3 tools/first_line.py --app target/release/skydive-for-all --key-file key.txt --write
```

First on a Mac, as [above](#macos). Then on Linux, with the package that came out of it:

```sh
cargo fetch --locked
python3 tools/release.py OUT skydive-for-all-macos-arm64.tar.gz
```

It builds the programs, adds the licenses of every crate, makes the packages, writes `SHA256SUMS` and checks the result. It
downloads nothing. With the same commit, the same Rust and the same MinGW-w64, the files come out identical.

Release 0.5.0 was built with Rust 1.99.1, and the one for macOS with Rust 1.100.1.

## Where things are

| Folder | What is there |
| --- | --- |
| `src/core/` | What does not depend on the system: the task loop, the commands, the checks before each action, memory and logs |
| `src/run/` | From the voice and the watcher to the task loop, and what the capsule says |
| `src/openai/` | The model, the live transcription and the spending |
| `src/win/`, `src/linux/`, `src/mac/` | Capture, input, windows, microphone and capsule of each system |
| `src/phone/`, `src/ios/`, `phone/` | To [drive an iPhone](IPHONE.md): from the computer, the engine inside its own app, and what goes on the phone |
| `src/companion.rs`, `src/capsule.rs` | The drop, with its light in each state, and what the capsules of the three systems share |
| `src/locale.rs`, `src/locale/` | The texts of the app in each language |
| `packaging/`, `tools/` | The installers and the release |
| `sdk/python/` | The Python SDK |

`skydive-for-all probe` (Linux) tries each part on its own: capture, windows, keys, transcription. `src/linux/probe.rs` lists
its commands.

## Add a language to the app

What the app says is in English, with its translations next to it: in `src/locale.rs`, in `src/locale/panel.rs` for the settings
and, for what is only said once, where it is said. Add your language to `Locale` and the compiler will take you to each missing
text. The app of the iPhone has its own in the two `Localizable.xcstrings` of `phone/ios`. People can already talk to it in any
language.
