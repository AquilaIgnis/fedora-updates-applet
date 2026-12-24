# Styling

## Theme

Open the gear in the panel (or press `Ctrl+,`) and pick a theme. `Left` and `Right` also change it.

| Choice  | Result                                          |
| ------- | ----------------------------------------------- |
| Default | Follows your desktop's light or dark preference |
| Light   | Always light                                    |
| Dark    | Always dark                                     |

Default reads the `color-scheme` setting from the XDG desktop portal and updates while the applet is running.
Without a preference or a portal, it is light. With the GTK or GNOME portal you can set it like this:

```sh
gsettings set org.gnome.desktop.interface color-scheme prefer-dark
```

The panel uses its own light and dark colors, which you can replace in the settings file (see [Colors](#colors)).
GTK and Qt themes are not applied to it.

## Settings file

`~/.config/fedora-updates-applet/settings`, or under `$XDG_CONFIG_HOME` if set.

Write one `key=value` per line. Lines starting with `#` or `;` are comments.
The applet rereads the file when you open the panel or its settings, and keeps your other lines when it saves a choice.
Lines it cannot read are skipped and reported in its terminal output.

| Key              | Values                                       | Default  |
| ---------------- | -------------------------------------------- | -------- |
| `theme`          | `system`, `light`, `dark`                    | `system` |
| `check_interval` | Minutes or hours, like `45m` or `2h` (5m to 168h) | `30m`    |

## Colors

Each theme has its own colors. Start the key with `light.` or `dark.` and give a `#rrggbb` value, such as `dark.button=#a6e3a1`.
Anything you leave out keeps its built-in color. Status colors and tray icons do not change.

Start with the general keys. They color most of the panel.

| Key          | Used for                                                              |
| ------------ | --------------------------------------------------------------------- |
| `background` | The panel. Surfaces, borders and hover shades are derived from it     |
| `text`       | Titles and names                                                      |
| `muted`      | Subtitles, headers and small icons                                    |
| `accent`     | Buttons, the selected option and switches that are on                 |
| `danger`     | The delete button                                                     |

Then override single things as needed. Each follows a general key until you set it.

| Key                  | Used for                                             | Follows               |
| -------------------- | ---------------------------------------------------- | --------------------- |
| `button`             | Refresh button and selected option                   | `accent`              |
| `button_text`        | Text on them                                         | Readable on `button`  |
| `button_hover`       | Refresh button under the pointer                     | `button`              |
| `cancel_button`      | Cancel, when deleting a repository                   | `control_background`  |
| `danger_text`        | Text on the delete button                            | Readable on `danger`  |
| `switch_on`          | A switch that is on                                  | `accent`              |
| `switch_off`         | A switch that is off                                 | `background`, `text`  |
| `switch_knob`        | The round knob, on and off                           | Readable when on, white when off |
| `header_text`        | Column and section headers                           | `muted`               |
| `version_text`       | New version numbers                                  | `text`                |
| `warning_text`       | Warnings, errors and the delete question             | Built-in              |
| `warning_background` | Behind warnings and errors                           | `background`          |
| `border`             | Edge of the panel and tooltips                       | `background`, `text`  |
| `divider`            | Lines between rows                                   | `background`, `text`  |
| `section_background` | Behind column and section headers                    | `background`, `text`  |
| `row_hover`          | A package under the pointer                          | `background`, `text`  |
| `tooltip_background` | Tooltips                                             | `background`, `text`  |
| `scrollbar`          | Scroll position marker                               | `background`, `text`  |
| `icon`               | Gear, close, clock, trash and package icons          | `muted`               |
| `control_background` | Behind the option selectors, and hovered icon buttons | `background`, `text` |
| `control_active`     | The open gear and a hovered option                   | `background`, `accent` |

Catppuccin Mocha for dark and Latte for light:

```
dark.background=#1e1e2e
dark.text=#cdd6f4
dark.muted=#a6adc8
dark.accent=#89b4fa
dark.danger=#f38ba8

light.background=#eff1f5
light.text=#4c4f69
light.muted=#6c6f85
light.accent=#1e66f5
light.danger=#d20f39
```

## Tray icon

The applet draws its own tray icons, so they look the same with any icon theme.

| State             | Icon             | Color     |
| ----------------- | ---------------- | --------- |
| Checking          | Refresh arrows   | Grey-blue |
| Updates available | Download arrow   | Blue      |
| Up to date        | Check mark       | Green     |
| Partial results   | Download arrow   | Orange    |
| Check failed      | Exclamation mark | Red       |

The theme setting does not change them.
