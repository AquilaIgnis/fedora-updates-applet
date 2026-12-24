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

## Step 1: lighter update check, compact package list

Measured 2026-12-24, same machine. "Before" is commit 243dbcc, built with the same release profile.

### Processes of one check

`python3 benchit/check.py`, median of 3 runs.

| Command             | Before         | After          |
| ------------------- | -------------- | -------------- |
| `dnf5 repoquery`    | 201 MB, 0.51 s | 179 MB, 0.43 s |
| `flatpak remote-ls` | 493 MB, 1.45 s | 52 MB, 0.33 s  |
| `flatpak list`      | not run        | 19 MB, 0.02 s  |

- `flatpak` needed that much because asking `remote-ls` for names or versions loads every AppStream
  catalog. It is now asked for refs and origins only, names come from `flatpak list`, and versions
  are read from the catalogs by the applet (`src/appstream.rs`).
- `dnf5` skips optional metadata and runs with `MALLOC_ARENA_MAX=1`.
- The script confirms both find the same updates. Separately, `cargo test -- --ignored` matched the
  versions read against `flatpak remote-ls` for all 12845 refs of both remotes.

### Package list

`cargo bench --bench packages`

| Measure              | 300 before | 300 after | 3000 before | 3000 after |
| -------------------- | ---------- | --------- | ----------- | ---------- |
| Bytes kept           | 76406      | 13165     | 644160      | 133064     |
| Peak while parsing   | 112406     | 29379     | 1004160     | 297752     |
| Allocations          | 1509       | 14        | 15012       | 14         |
| Parse time           | 60 µs      | 48 µs     | 868 µs      | 603 µs     |

- Huffman coding was not adopted. Names and versions are 8191 bytes for 300 packages, and the best
  code over single bytes would still need 4695, before its table and decoding on every draw.

### Catalog scan

`cargo bench --bench appstream_scan`, on Flathub's catalog with one ref that is never found.

| Input                                        | Time   | Peak heap |
| -------------------------------------------- | ------ | --------- |
| `appstream.xml`, 53.9 MB                     | 4.5 ms | 787 kB    |
| `appstream.xml.gz`, 11.8 MB                  | 62 ms  | 863 kB    |

| Finding the ends of 4895 entries, in memory  | Time    |
| -------------------------------------------- | ------- |
| `memchr::memmem` (SIMD)                      | 1.1 ms  |
| `str::matches`                               | 12.0 ms |
| Byte by byte                                 | 90.9 ms |

### The applet itself

`python3 benchit/applet.py before=... after=...`, median of 3 runs, 300 RPMs and 10 Flatpaks.
Private dirty memory is unchanged: the step is about the processes above.

| State                  | Before  | After   |
| ---------------------- | ------- | ------- |
| Tray, idle             | 4.4 MB  | 4.3 MB  |
| Panel open             | 48.9 MB | 48.8 MB |
| Panel closed           | 50.9 MB | 50.9 MB |
| Closed, 10 reopens     | 52.6 MB | 52.5 MB |

### Growth over repeated checks (fixed by step 2)

The idle applet's private dirty memory grows with each check, before and after this step:

| Checks                               | 1       | 10      | 30      | 60      | 100     |
| ------------------------------------ | ------- | ------- | ------- | ------- | ------- |
| Before                               | 4404 kB | 5576 kB | 6508 kB |         |         |
| After                                | 4404 kB | 5456 kB | 6108 kB |         |         |
| After, a second run                  | 4336 kB | 5456 kB | 6008 kB | 6396 kB | 6584 kB |
| After, applet `MALLOC_ARENA_MAX=1`   | 4108 kB | 4480 kB | 4828 kB | 5020 kB | 5188 kB |

About half is glibc's per-thread heaps. The rest, about 4 kB a check late in the run, has not been
traced.

## Step 2: the panel in its own process

Measured 2026-12-24, same machine. "Before" is commit ca235d9. `python3 benchit/applet.py
before=... after=...`, median of 3 runs, 300 RPMs and 10 Flatpaks, in headless Mutter.

| State                           | Before   | After    |
| ------------------------------- | -------- | -------- |
| Tray, idle, private dirty       | 4.7 MB   | 2.7 MB   |
| Tray, idle, RSS                 | 22.1 MB  | 15.5 MB  |
| Tray, idle, threads             | 35       | 5        |
| Panel open, private dirty       | 49.2 MB  | 50.9 MB  |
| Panel open, PSS                 | 105.8 MB | 108.2 MB |
| Panel open, RSS                 | 173.5 MB | 187.6 MB |
| Panel closed, private dirty     | 50.8 MB  | 2.8 MB   |
| Panel closed, RSS               | 175.3 MB | 15.6 MB  |
| Then 10 reopens and 30 checks   | 54.1 MB  | 2.9 MB   |
| First frame, first opening      | 206 ms   | 224 ms   |
| First frame, reopening          | 21 ms    | 213 ms   |
| CPU time for each reopening     | 29 ms    | 256 ms   |
| Binary on disk                  | 44.8 MB  | 45.0 MB  |

- With the panel open there are two processes, so RSS counts the pages they share twice. PSS does
  not.
- The cost is reopening: GPUI, the GPU driver and the fonts start again each time.
- "First frame" is from the `Show` call to the first buffer attached to a surface.
- CPU time includes the fake tools and, after this step, the ended panel processes.
- The growth over checks is gone: 2724 kB of private dirty memory after one check, 2884 kB after
  100.
