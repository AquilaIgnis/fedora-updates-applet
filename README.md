# Fedora Updates Applet oalgo

This is a disto ,shell,desktop environment agnostic no dependencies applet utility to check for updates
on any fedora distribution. oalgo
Why ? Because don't have to install the 200 dependencies the usual gnome or kde🤮 program.

- Highly performant SIMD ,multi-threaded daemon .
- GPU accelerated, [customizable](docs/styling.md) UI .
- No dependencies , is a static binary.
- Built for performance 1.8 MB ram on idle.

## Look

<p align="center">
  <img href="#" src="repo/1.png" width="32%">
  <img href="#" src="repo/2.png" width="32%">
  <img href="#" src="repo/3.png" width="32%">
</p>

# Install

```bash
sudo dnf copr enable acidburnmonkey/invigilatus
sudo dnf install fedora-updates-applet
```

Start the daemon

```bash
systemctl --user enable --now fedora-updates-applet.service
```

---

## Build from source

Install the build tools (needs Rust 1.100 or newer):

```sh
sudo dnf install git cargo gcc fontconfig-devel freetype-devel libxcb-devel libxkbcommon-devel libxkbcommon-x11-devel
```

Build and install:

```sh
git clone https://github.com/AquilaIgnis/fedora-updates-applet.git
cd fedora-updates-applet
cargo install --path . --locked
```

Start it now and at every login:

```sh
install -Dm644 -t ~/.config/systemd/user data/fedora-updates-applet.service
systemctl --user daemon-reload
systemctl --user enable --now fedora-updates-applet.service
```

If your window manager does not start `graphical-session.target`, add
`~/.cargo/bin/fedora-updates-applet --daemon` to its autostart instead.

# Dev

UI mock downloads

```
/usr/bin/python3 -I benchit/mock_update.py
```

## Build

Local tar

```bash
tar -czf ~/rpmbuild/SOURCES/fedora-updates-applet-1.0.0.tar.gz \
      --exclude=__pycache__ \
      --transform 's,^,fedora-updates-applet-1.0.0/,' \
      Cargo.toml Cargo.lock build.rs src tests benchit data docs .github README.md License project.spec

```

run binary

```
cargo run --release
```
