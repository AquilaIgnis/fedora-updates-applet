# Settings

Open the gear in the panel (or press `Ctrl+,`) to change settings, or edit the settings file.

## Settings file

`~/.config/fedora-updates-applet/settings`, or under `$XDG_CONFIG_HOME` if set.

Write one `key=value` per line. Lines starting with `#` or `;` are comments.
The applet rereads the file when you open the panel or its settings and at each update check, and keeps your
other lines when it saves a choice.
Lines it cannot read are skipped and reported in its terminal output.

| Key              | Values                                            | Default  | In the panel    |
| ---------------- | ------------------------------------------------- | -------- | --------------- |
| `check_interval` | Minutes or hours, like `45m` or `2h` (5m to 168h) | `30m`    | Check every     |
| `flatpak`        | `on`, `off`                                       | `on`     | Flatpak remotes |
| `tray_icon`      | `always`, `updates`                               | `always` | Tray icon       |

With `flatpak=off` the applet does not check for Flatpak updates.

With `tray_icon=updates` the icon is hidden while everything is up to date, on trays that hide idle items.
Run the applet again to open the panel while the icon is hidden.

Theme and color keys are described in [Styling](styling.md).
