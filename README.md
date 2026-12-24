# Fedora Updates Applet oalgo

This is a disto ,shell,desktop environment agnostic no dependencies applet utility to check for updates
on any fedora distribution. oalgo
Why ? Because don't have to install the 200 dependencies the usual gnome or kde🤮 program.

- Highly performant SIMD ,multi-threaded daemon .
- GPU accelerated, [customizable](docs/styling.md) UI .

## Look

<p align="center">
  <img src="repo/1.png" width="32%">
  <img src="repo/2.png" width="32%">
  <img src="repo/3.png" width="32%">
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

# Dev

## Build

Local tar

```bash
tar -czf ~/rpmbuild/SOURCES/fedora-updates-applet-0.1.0.tar.gz \
      --exclude=__pycache__ \
      --transform 's,^,fedora-updates-applet-0.1.0/,' \
      Cargo.toml Cargo.lock build.rs src tests benchit data docs .github README.md License project.spec

```

run tests

```
cargo run -- --tests
```

run binary

```
cargo run --release
```
