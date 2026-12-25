# Commands

```
fedora-updates-applet [--daemon | --window | --check | --install | --status | --quit | --help | --version]
```

It takes one option at a time.

## Starting the applet

| Option      | What it does                                                                             |
| ----------- | ---------------------------------------------------------------------------------------- |
| (none)      | Starts in the tray, or in a window if no tray appears within 10 seconds                  |
| `--daemon`  | Stays in the tray, waiting for it as long as needed, and never opens a window on its own |
| `--window`  | Skips the tray and shows the panel. It runs separately from an applet in the tray        |
| `--help`    | Prints the version and the options. `-h` works too                                       |
| `--version` | Prints the version. `-v` works too                                                       |

Only one applet runs in the tray. Starting it again without an option opens the panel of the running one.

## Controlling a running applet

These send a request to the applet already running, print its answer and exit. They do not start one, and
they ignore an applet started with `--window`.

| Option      | What it does                                                   |
| ----------- | -------------------------------------------------------------- |
| `--check`   | Checks for updates again                                       |
| `--install` | Installs the listed updates                                    |
| `--status`  | Prints the updates and how an installation is going            |
| `--quit`    | Stops the applet. A package upgrade already running carries on |

`--install` asks for no confirmation and returns at once, so follow it with `--status`. System packages need
your password, in the polkit prompt on your desktop.

They need no display, so they also work from a console or over SSH as your user. They exit with status 0, or
with 1 and a message if the request cannot be done, such as when the applet is not running.
