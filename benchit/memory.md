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

## Step 3: release build profile

Measured 2026-12-24, same machine. "Before" is commit 11599b1 with cargo's default release profile.
"After" sets `lto = "fat"`, `codegen-units = 1` and `strip = true`, and `build.rs` packs the
relative relocations.

| Measure                                | Before   | After   |
| -------------------------------------- | -------- | ------- |
| Binary on disk                         | 45.0 MB  | 24.5 MB |
| `.data.rel.ro`, private once relocated | 1152 kB  | 685 kB  |
| Relocation records                     | 1520 kB  | 16 kB   |
| Load and exit (`--help`), median       | 1.23 ms  | 1.01 ms |
| Tray, idle, private dirty              | 2.7 MB   | 2.3 MB  |
| Tray, idle, RSS from a cold cache      | 14.8 MB  | 14.4 MB |
| Panel open, private dirty              | 47.8 MB  | 47.6 MB |
| Panel open, PSS                        | 100.0 MB | 95.4 MB |
| First frame, cold                      | 245 ms   | 233 ms  |
| First frame, reopening                 | 211 ms   | 212 ms  |
| CPU time for each scrolled frame       | 0.88 ms  | 0.84 ms |
| Parse 300 packages                     | 47 µs    | 42 µs   |
| Scan the catalog                       | 4.5 ms   | 4.3 ms  |
| Scan the gzip catalog                  | 63 ms    | 63 ms   |

- The panel rows and tray private dirty are from `benchit/compare.py`, median of 5 interleaved runs.
  Panel private dirty varies between invocations: the unchanged "before" binary read 45.6 to
  50.9 MB in `applet.py` runs.
- The tray's RSS hardly moves although its read-only data shrank by 1.8 MB (mostly the relocation
  records): fat LTO leaves 1.4 MB more code mapped. Those pages are shared and reclaimable.

### What it costs

| Measure                                   | Before | After   |
| ----------------------------------------- | ------ | ------- |
| Release build from nothing                | 42 s   | 142 s   |
| `cargo build --release` after an edit     | 3.8 s  | 99 s    |
| `cargo test --release` after an edit      | 4.5 s  | 101 s   |
| Release build after editing a notes file  | 3.8 s  | nothing |

- `CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` before a command brings
  back the old speed (3.5 s after an edit; its dependencies are built once, in 37 s).
- `strip` removes function names, so heaptrack and backtraces need
  `CARGO_PROFILE_RELEASE_STRIP=false`.

### Not adopted

All with packed relocations and `strip`. RSS is from a cold cache, the other memory from
`applet.py`. These are other runs than the table above, so they differ a little.

| Measure                   | thin LTO | fat (used) | abort    | `s`      | `z`     |
| ------------------------- | -------- | ---------- | -------- | -------- | ------- |
| Binary                    | 31.7 MB  | 24.5 MB    | 21.6 MB  | 18.1 MB  | 16.6 MB |
| Release build             | 40 s     | 142 s      | 130 s    | 105 s    | 92 s    |
| Tray, private dirty       | 2.6 MB   | 2.3 MB     | 2.2 MB   | 2.2 MB   | 2.3 MB  |
| Tray, RSS                 | 13.6 MB  | 14.4 MB    | 12.8 MB  | 13.3 MB  |         |
| Panel open, PSS           | 107.2 MB | 103.4 MB   | 101.4 MB | 99.5 MB  | 98.3 MB |
| Load and exit             | 1.21 ms  | 0.99 ms    | 1.00 ms  | 1.02 ms  | 1.02 ms |
| CPU for a scrolled frame  |          | 0.84 ms    |          | 0.90 ms  |         |
| Parse 300 packages        |          | 42 µs      |          | 53 µs    | 74 µs   |
| Scan the gzip catalog     |          | 63 ms      |          | 64 ms    | 78 ms   |

"abort" is fat with `panic = "abort"`, "`s`" and "`z`" are fat with that `opt-level`.

- `opt-level = "s"` loses the speed gains (a frame costs what it did before, parsing more) for
  1 MB less RSS in the tray (shared code) and 4 MB less PSS with the panel open. It opened the
  panel 9 ms sooner from a cold cache.
- `opt-level = "s"` with this crate kept at 3 is no use: 23.5 MB, probably because much of GPUI's
  generic code is compiled into this crate.
- `opt-level = "z"` is slower again (also 15% more CPU a frame, by clock ticks).
- `panic = "abort"` saves almost no private memory, and panics that `blocking` and `async-task`
  catch today would end the process.
- Thin LTO builds as fast as no LTO, but barely improves private memory or load time.

```sh
/usr/bin/python3 -I benchit/compare.py before=target/bench/previous after=target/release/fedora-updates-applet
hyperfine --shell=none --warmup 500 --runs 3000 \
    'target/bench/previous --help' 'target/release/fedora-updates-applet --help'
```

A variant is built with `CARGO_PROFILE_RELEASE_OPT_LEVEL=s` or `CARGO_PROFILE_RELEASE_PANIC=abort`
and its own `CARGO_TARGET_DIR`.

## Step 4: two programs

Measured 2026-12-24, same machine. "Before" is commit d7082f9, one program for both. "After" is
`fedora-updates-applet` and `fedora-updates-applet-panel`, so the applet, which runs all the time,
holds no panel code and loads no windowing libraries.

| Measure                                      | Before   | After    |
| -------------------------------------------- | -------- | -------- |
| Applet on disk                               | 24.5 MB  | 8.2 MB   |
| Panel program on disk                        |          | 23.0 MB  |
| Tray, idle, private dirty                    | 2.3 MB   | 1.8 MB   |
| Tray, idle, PSS                              | 11.3 MB  | 6.9 MB   |
| Tray, idle, RSS                              | 14.6 MB  | 9.8 MB   |
| `--status` command, RSS                      | 9.3 MB   | 6.1 MB   |
| Panel open, private dirty                    | 50.0 MB  | 49.6 MB  |
| Panel open, PSS                              | 103.1 MB | 105.8 MB |
| Panel open, RSS                              | 181.9 MB | 176.2 MB |
| First frame, cold                            | 224 ms   | 223 ms   |
| First frame, reopening                       | 214 ms   | 215 ms   |
| CPU time for each scrolled frame             | 0.82 ms  | 0.80 ms  |
| `cargo build --release` after an edit        | 99 s     | 97 s     |
| `cargo test --release` after an edit         | 101 s    | 102 s    |

- The first frames and the frame time are from `benchit/compare.py`, 9 rounds of 600 presses, the
  other memory from `applet.py`, 3 runs. The panel-open rows add up both processes.
- PSS with the panel open rises by about 3 MB: the two processes no longer share one file's code.
- Together the programs take 31.3 MB on disk instead of 24.5.
- A rebuild takes no longer: the two link steps run side by side.
- The time of a frame is noisy: a 5-round run read 0.91 ms before and 0.99 ms after.

```sh
mkdir -p target/bench/previous    # holds the committed build's program or programs
/usr/bin/python3 -I benchit/compare.py before=target/bench/previous/fedora-updates-applet \
    after=target/release/fedora-updates-applet --rounds 9 --presses 600
```

## Step 5: fewer fonts

Measured 2026-12-24, same machine, 435 font files (233 MB) installed. "Before" is commit b8a19eb,
where the panel loads them all. "After", the applet gives it 67 of them (66 MB).

| Measure                                      | Before   | After    |
| -------------------------------------------- | -------- | -------- |
| First frame after a boot                     | 363 ms   | 241 ms   |
| First frame, reopening                       | 215 ms   | 204 ms   |
| CPU time for each scrolled frame             | 0.88 ms  | 0.87 ms  |
| Panel open, private dirty                    | 47.7 MB  | 47.5 MB  |
| Panel open, PSS                              | 98.2 MB  | 98.1 MB  |
| Tray, idle, before any panel, private dirty  | 1824 kB  | 1836 kB  |
| Tray, idle, after 40 openings, private dirty | 1868 kB  | 1972 kB  |

- From `benchit/compare.py`, 7 rounds, which now drops the font files from the page cache too:
  until then its cold first frame left them cached and hid most of this.
- Finding the fonts takes the applet 15 ms, at startup and after each panel closes.

The sets tried, cold first frame and reopening, against all fonts at 366 and 214 ms:

| Set                                                   | Files | Cold   | Reopening |
| ----------------------------------------------------- | ----- | ------ | --------- |
| fontconfig's fallback chain alone                     | 42    | 225 ms | 202 ms    |
| with bold faces of its proportional families (used)   | 68    | 245 ms | 204 ms    |
| with bold faces of all its families                   | 84    | 251 ms | 202 ms    |
| with every weight from regular to bold                | 101   | 266 ms | 206 ms    |

The chain alone drew no bold in fallback scripts and no emoji.
