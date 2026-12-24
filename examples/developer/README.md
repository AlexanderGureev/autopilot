# developer

One step takes a prompt and returns its first line as `title`. You need the [installed CLI](../../README.md#first-run), Git and Python 3, but no model.

```sh
git clone --depth 1 https://github.com/AlexanderGureev/autopilot.git
cd autopilot/examples/developer
autopilot run --workflow developer --input prompt=Hello
```

A screen with the progress opens. The `describe` step works for about five seconds, then the screen closes and `title = "Hello"` stays in the terminal.

The step is set in [workflows/developer.toml](workflows/developer.toml), its program is [bin/describe](bin/describe). Replace the pause in it with your own work.

This project also has a queue of prompts and development with Codex. They need a separate Git repository with these files at its root. The commands are in `autopilot get examples developer`.
