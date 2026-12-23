# Security

Skydive for All controls the desktop of whoever runs it, so its bugs matter.

**To report a vulnerability**, use *Security → Report a vulnerability* in this repository. It stays private until there is a fix.
Do not open a public issue. Only the latest release gets fixes.

What we want to know about, for example:

- a web page, or a program of another user, that gets to use the local API or the settings, or to close the app;
- the API key, the token or what the user says ending up in a log, an error or another program;
- the app acting on a password manager, a sign-in window or a locked session;
- an installer that writes outside its folders or follows a link.

What we already know:

- Any program of the same user can read the token and give tasks to the app, as it could already use the mouse and the keyboard.
- Text on the screen can try to mislead the model. It is told that the screen never gives instructions, but no model resists
  every attempt.
- On Linux the app cannot tell password fields apart.
