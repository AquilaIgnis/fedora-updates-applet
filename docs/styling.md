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

The panel uses its own light and dark colors. GTK and Qt themes are not applied to it.

## Settings file

`~/.config/fedora-updates-applet/settings`, or under `$XDG_CONFIG_HOME` if set.

```
theme=system
```

Values are `system` (Default), `light` and `dark`. Restart the applet after editing the file.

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
