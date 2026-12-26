# Contributing

Bug reports, fixes and new languages are welcome.

- **To report a bug**, say your system, the version (`skydive-for-all --version`), what you asked for and what happened. Do not
  attach screenshots or logs without looking at them first, and never the file `token` or those with your keys.
- **To send a change**, open a pull request with one thing in it. Run the [tests](docs/BUILDING.md#tests); if you fix a bug, add
  the test that would have caught it.
- **Before a large change**, open an issue, so that nobody works twice.

A few rules of the code:

- What does not depend on the system goes in `src/core/`, which has no `unsafe` code and calls no system API. Only `clock.rs` does,
  to know what day and time it is.
- Nothing the user says, types or sees goes to the logs: only times, sizes, fixed names, positions on the screen, shortcuts and
  names of apps.
- What the model reads is in English. What the user reads is in all the languages of `src/locale.rs`.
- A change to the local API changes the app, `ctl`, the SDK and `docs/LOCAL-API.md` at the same time.

By contributing you agree that your work is under the [MIT License](LICENSE).
