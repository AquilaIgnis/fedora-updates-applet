# Memory use

Measured 2026-12-24 on a release build.

Environment: Fedora 45, kernel 7.3.10, rustc 1.100.1, dnf5 5.4.10, flatpak 1.18.6, NVIDIA RTX 4080 SUPER
(driver 620.85.02).

Sizes in kB are as the tools print them. MB is kB / 1000.

## Update check

| Process                 | Peak or current RSS | Raw                              |
| ----------------------- | ------------------- | -------------------------------- |
| `flatpak remote-ls`     | 493 MB peak         | 492480 to 492860 kB, 4 runs      |
| `dnf5 repoquery`        | 201 MB peak         | 200756 kB, 1 run                 |
| Applet in the tray      | 21 MB resident      | 21424 kB, private dirty 4568 kB  |
| `--check` command       | 10 MB peak          | 9524 to 9876 kB, 3 runs          |

- `flatpak` took 1.4 to 2.0 s and `dnf5` 0.53 s.
- The applet's peak went from 21368 to 21424 kB across the checks. `dnf5` and `flatpak` are separate
  processes, so their memory is released when they exit.
- `dnf5` was measured without `--refresh`. `--check` adds it, so a real check may use more.
- Whether the applet's panel had been opened before the reading was not recorded.
- Why `flatpak` needs this much has not been investigated.

Commands:

```sh
/usr/bin/time -f "%MkB %es" dnf5 --quiet --assumeno --color=never \
    --setopt='*.skip_if_unavailable=False' repoquery --upgrades --latest-limit=1 \
    --queryformat='%{name}\n' >/dev/null
LC_ALL=C.UTF-8 /usr/bin/time -f "%MkB %es" flatpak remote-ls --updates \
    --columns=name,application,version,branch,arch,origin >/dev/null
/usr/bin/time -f "%MkB %es" target/release/fedora-updates-applet --check    # needs a running applet
pid=$(pgrep -of fedora-updates-applet)
grep -E '^Vm(RSS|HWM)' /proc/$pid/status
grep -E '^(Pss|Private_Dirty)' /proc/$pid/smaps_rollup
```

## `--check` command, heap

`heaptrack target/release/fedora-updates-applet --check`

| Measure                       | Value     |
| ----------------------------- | --------- |
| Peak heap                     | 165.66 kB |
| Allocation calls              | 195       |
| Not freed at exit             | 65.29 kB  |
| Peak RSS with heaptrack's own | 14.51 MB  |

## Parsing the settings file

A 3-line, 44-byte file, one run.

| Measure          | Value     |
| ---------------- | --------- |
| Peak heap        | 181 bytes |
| Allocations      | 5         |
| Kept afterwards  | 0 bytes   |
| `Settings` value | 440 bytes |
| Time             | 9.2 µs    |

From the repository root:

```sh
CARGO_PKG_NAME=fedora-updates-applet rustc --edition 2024 -O benchit/settings_parse.rs -o target/settings_parse
target/settings_parse ~/.config/fedora-updates-applet/settings
```

## Panel window

`heaptrack target/release/fedora-updates-applet --window`, a 36 s run.

| Measure                       | Value    |
| ----------------------------- | -------- |
| Peak heap                     | 46.27 MB |
| Peak RSS with heaptrack's own | 278.5 MB |
| Not freed at exit             | 34.17 MB |

Of the memory not freed, 29.7 MB was allocated by the NVIDIA driver, 3.5 MB from the applet binary
(including its Rust libraries) and about 1 MB by other system libraries. Not freed at exit does not show a
leak. Whether memory grows over repeated panel openings has not been measured.
