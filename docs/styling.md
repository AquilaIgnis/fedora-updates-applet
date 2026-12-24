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

The tray asks your icon theme for these names:

| State             | Icon name                   |
| ----------------- | --------------------------- |
| Checking          | `view-refresh`              |
| Updates available | `software-update-available` |
| Up to date        | `emblem-default`            |
| Partial results   | `dialog-warning`            |
| Check failed      | `dialog-error`              |

To change how they look, change your icon theme. If a theme lacks an icon, the applet provides its own (tested with Waybar).
Icons inside the panel do not follow the icon theme.
