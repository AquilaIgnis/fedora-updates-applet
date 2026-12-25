#!/usr/bin/python3
"""Shows the panel updating packages, without updating anything.

    /usr/bin/python3 -I benchit/mock_update.py [--packages N] [--speed X] [--fail]

Builds the programs and runs them on your desktop in a `bwrap` sandbox where `pkexec`,
`systemd-run`, `dnf5` and `flatpak` are fakes: nothing is downloaded, installed or run as
root, and an installed applet is left alone. Your settings are read but cannot be changed.

Move the pointer onto the panel and click "Update all". F11 turns it into a window that
stays open. Close the panel, or press Ctrl+C here, to end.
"""

import argparse
import os
import shlex
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# Name, version, architecture, MiB to download.
PACKAGES = [
    ("kernel-core", "7.3.11-300.fc45", "x86_64", 19.1),
    ("firefox", "147.0-1.fc45", "x86_64", 92.4),
    ("kernel-modules", "7.3.11-300.fc45", "x86_64", 45.3),
    ("bash", "5.3.9-1.fc45", "x86_64", 1.9),
    ("libreoffice-core", "26.2.1-2.fc45", "x86_64", 131.0),
    ("mesa-dri-drivers", "26.1.0-1.fc45", "x86_64", 12.6),
    ("systemd", "259.2-1.fc45", "x86_64", 4.4),
    ("glibc", "2.43-3.fc45", "x86_64", 2.3),
    ("gcc", "16.2.1-3.fc45", "x86_64", 43.2),
    ("vim-common", "9.2.1514-1.fc45", "noarch", 8.5),
    ("python3-libs", "3.15.1-1.fc45", "x86_64", 9.0),
    ("pipewire", "1.6.2-1.fc45", "x86_64", 0.2),
    ("openssl-libs", "3.5.5-1.fc45", "x86_64", 2.5),
    ("NetworkManager", "1.56.0-1.fc45", "x86_64", 2.2),
]
# As DNF does by default.
PARALLEL = 3
# Seconds between two drawings, and MiB each download gains in that time.
TICK = 0.2
GAIN = 2.0
# Installed beside the old one, so there is nothing to remove.
KERNEL = ("kernel-core", "kernel-modules")


def packages(count):
    extra = [
        (f"mock-library-{i}", "2.0-1.fc45", "x86_64", 1.0 + i % 7)
        for i in range(count - len(PACKAGES))
    ]
    return (PACKAGES + extra)[:count]


def nevra(package):
    name, version, arch, _ = package
    return f"{name}-0:{version}.{arch}"


def bar(subject, fraction, size):
    """One line as DNF draws it: with a bar while under way, without once finished."""
    drawn = f" [{'=' * int(18 * fraction):<18}]" if fraction < 1 else ""
    left = "00m00s" if fraction >= 1 else f"00m{int((1 - fraction) * 9) + 1:02}s"
    return (f"{subject:<60} {int(100 * fraction):>3}%{drawn} |  10.0 MiB/s | "
            f"{size * fraction:>6.1f} MiB |  {left}")


def redraw(finished, active, above):
    """Replaces the `above` lines still under way with the new state."""
    text = f"\x1b[{above - 1}A\r\x1b[0J" if above > 1 else "\r\x1b[0J" if above else ""
    text += "".join(line + "\n" for line in finished) + "\n".join(active)
    return text + "\x1b]9;4;1;50\x1b\\"


def downloads(waiting, fail):
    total = len(waiting)
    waiting = list(waiting)
    active, above, done = [], 0, 0
    yield "Downloading Packages:\n\x1b[?25l", TICK
    while waiting or active:
        while waiting and len(active) < PARALLEL:
            active.append([waiting.pop(0), 0.0])
        finished, running = [], []
        for transfer in active:
            package, size = transfer[0], transfer[0][3]
            transfer[1] = min(size, transfer[1] + GAIN)
            if transfer[1] == size:
                finished.append(bar(" " + nevra(package), 1, size))
            else:
                running.append(bar(" " + nevra(package), transfer[1] / size, size))
        active = [t for t in active if t[1] < t[0][3]]
        done += len(finished)
        yield redraw(finished, running, above), TICK
        above = len(running)
        if fail and done >= total // 2:
            yield ("\n>>> Curl error (28): Timeout was reached for "
                   "https://mirror.example.invalid/mock.rpm\n"), TICK
            return


def transaction(chosen):
    steps = [("Installing" if p[0] in KERNEL else "Upgrading", p) for p in chosen]
    for name, _, arch, size in chosen:
        if name not in KERNEL:
            steps.append(("Removing", (name, "1.0-1.fc45", arch, size)))
    total = len(steps) + 2
    yield "\nRunning transaction\n", TICK
    for at, check in enumerate(["Verify package files", "Prepare transaction"], 1):
        yield bar(f"[{at}/{total}] {check}", 1, 0) + "\n", TICK * 3
    for at, (verb, package) in enumerate(steps, 3):
        subject = f"[{at}/{total}] {verb} {nevra(package)}"
        parts = [1] if verb == "Removing" else [0.3, 0.7, 1]
        for i, fraction in enumerate(parts):
            line = bar(subject, fraction, package[3])
            yield redraw([], [line], 1 if i else 0), TICK
        yield "\n", 0
    if any(p[0] == "kernel-core" for p in chosen):
        kernel = nevra(next(p for p in chosen if p[0] == "kernel-core"))
        # Building the boot image is what takes long on a real system.
        yield f">>> Running %posttrans scriptlet: {kernel}\n", 4
        yield f">>> Finished %posttrans scriptlet: {kernel}\n", TICK
    yield "\x1b]9;4;0;0\x1b\\\x1b[?25hComplete!\n", TICK


def output(count, fail):
    """What DNF writes, piece by piece, each with how long to wait after it."""
    chosen = packages(count)
    yield "Updating and loading repositories:\nRepositories loaded.\n", 1
    yield from downloads(chosen, fail)
    if not fail:
        yield from transaction(chosen)


def play(options, arguments):
    """Stands in for `systemd-run`, writing where it was told the service's output goes."""
    if options.print:
        for text, _ in output(options.packages, options.fail):
            sys.stdout.write(text)
        return int(options.fail)
    log = next(a.split("truncate:", 1)[1] for a in arguments
               if a.startswith("--property=StandardOutput=truncate:"))
    with open(log, "w") as out:
        for text, delay in output(options.packages, options.fail):
            out.write(text)
            out.flush()
            time.sleep(delay / options.speed)
    if not options.fail:
        # The check that follows finds nothing left.
        Path("/run/mock-installed").touch()
    return int(options.fail)


def fakes(directory, options):
    """Writes the programs that stand in for the real ones."""
    rows = "".join(f"{name}\t{arch}\t{version}\tupdates\n"
                   for name, version, arch, _ in packages(options.packages))
    (directory / "updates").write_text(rows)
    again = [sys.executable, "-I", str(Path(__file__).resolve()), "play",
             f"--packages={options.packages}", f"--speed={options.speed}"]
    again += ["--fail"] if options.fail else []
    scripts = {
        "pkexec": '[ "$1" = --disable-internal-agent ] && shift\nexec "$@"',
        "systemd-run": f'exec {shlex.join(again)} -- "$@"',
        "dnf5": (f'case "$*" in *repoquery*) [ -e /run/mock-installed ] || '
                 f'cat {shlex.quote(str(directory / "updates"))} ;; esac'),
        "flatpak": "exit 0",
    }
    for name, body in scripts.items():
        (directory / name).write_text(f"#!/bin/sh\n{body}\n")
        (directory / name).chmod(0o755)
    return scripts


def sandbox(directory, names, environment):
    runtime = environment.get("XDG_RUNTIME_DIR")
    if not runtime:
        sys.exit("XDG_RUNTIME_DIR is not set: run this from your desktop session.")
    command = ["bwrap", "--ro-bind", "/", "/", "--dev-bind", "/dev", "/dev",
               "--proc", "/proc", "--unshare-user", "--unshare-pid", "--die-with-parent",
               # Hides the system bus, and takes the helper's log.
               "--tmpfs", "/run", "--perms", "0700", "--dir", runtime,
               "--ro-bind-try", "/run/udev", "/run/udev"]
    # What the panel needs of the session: the display and the desktop's color scheme.
    display = environment.get("WAYLAND_DISPLAY")
    sockets = [os.path.join(runtime, display)] if display else []
    sockets += [os.path.join(runtime, "bus"), environment.get("XAUTHORITY", "")]
    for socket in filter(None, sockets):
        command += ["--ro-bind-try", socket, socket]
    for name in names:
        program = f"/usr/bin/{name}"
        # Without the real one there is nothing to hide.
        if os.path.exists(program):
            command += ["--ro-bind", str(directory / name), program]
    return command


def run(options):
    # Optimized, as a debug build draws too slowly to judge an animation by. Without LTO a
    # rebuild takes seconds, and a folder of its own leaves a real release build alone.
    build = dict(os.environ, CARGO_PROFILE_RELEASE_LTO="off",
                 CARGO_PROFILE_RELEASE_CODEGEN_UNITS="16")
    target = ROOT / "target/mock"
    subprocess.run(["cargo", "build", "--locked", "--release", "--target-dir", str(target)],
                   cwd=ROOT, env=build, check=True)
    applet = target / "release/fedora-updates-applet"
    environment = dict(os.environ, PATH="/usr/bin")
    with tempfile.TemporaryDirectory(prefix="mock-update-") as temporary:
        directory = Path(temporary)
        names = fakes(directory, options)
        command = sandbox(directory, names, environment)
        print('\nMove the pointer onto the panel and click "Update all". '
              "Close it to end.", flush=True)
        try:
            return subprocess.run([*command, str(applet), "--window"],
                                  env=environment).returncode
        except KeyboardInterrupt:
            return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    # The sandbox's `systemd-run` calls back with these.
    parser.add_argument("mode", nargs="?", choices=["play"], help=argparse.SUPPRESS)
    parser.add_argument("--print", action="store_true",
                        help="with play: write DNF's output at once, to read it")
    parser.add_argument("--packages", type=int, default=len(PACKAGES),
                        help="how many to update (default %(default)s)")
    parser.add_argument("--speed", type=float, default=1.0,
                        help="2 is twice as fast, 0.5 half (default %(default)s)")
    parser.add_argument("--fail", action="store_true",
                        help="stop with a download error halfway")
    arguments, rest = sys.argv[1:], []
    if "--" in arguments:
        at = arguments.index("--")
        arguments, rest = arguments[:at], arguments[at + 1:]
    options = parser.parse_args(arguments)
    if options.packages < 1 or options.speed <= 0:
        parser.error("--packages and --speed must be more than 0")
    if options.mode == "play":
        return play(options, rest)
    return run(options)


if __name__ == "__main__":
    sys.exit(main())
