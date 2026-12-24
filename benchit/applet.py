#!/usr/bin/env python3
"""Memory, CPU and size of the whole applet, measured in a desktop of its own.

    python3 benchit/applet.py [LABEL=]BINARY... [--runs N] [--packages N] [--cycles N]
        [--checks N]

A BINARY is the applet. A `fedora-updates-applet-panel` beside it is the panel it opens, and its
processes are counted too; builds from before there were two programs have none.

Give more than one binary to compare them side by side, for example against commit 243dbcc:

    mkdir -p target/bench/before && git archive 243dbcc | tar -x -C target/bench/before
    cargo build --release --locked --manifest-path target/bench/before/Cargo.toml
    cargo build --release --locked
    python3 benchit/applet.py before=target/bench/before/target/release/fedora-updates-applet \\
        after=target/release/fedora-updates-applet

Everything is private to the run: a D-Bus bus that can start no services, a headless Mutter
on the real GPU, the settings directory, and fake `dnf5` and `flatpak` with an AppStream
catalog the size of Flathub's. Nothing on your desktop is touched. Needs mutter, bwrap,
dbus-daemon and PyGObject.

The fakes cost nothing, so what `dnf5` and `flatpak` themselves need is not measured here:
see check.py for that.
"""

import argparse
import json
import os
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

NAME = "local.FedoraUpdatesApplet"
PATH = "/local/FedoraUpdatesApplet"
ESCAPE, SHIFT, CONTROL, COMMA = 0xFF1B, 0xFFE1, 0xFFE3, 0x2C

BUS_CONFIG = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir={directory}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"""

WATCHER_XML = """<node><interface name="org.kde.StatusNotifierWatcher">
  <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
  <method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
  <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
  <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
  <property name="ProtocolVersion" type="i" access="read"/>
  <signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
</interface></node>"""


def watcher():
    """A stand-in tray host: accepts the item and reads it whenever it changes."""
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    items = []

    def read(name):
        bus.call(name, "/StatusNotifierItem", "org.freedesktop.DBus.Properties", "GetAll",
                 GLib.Variant("(s)", ("org.kde.StatusNotifierItem",)), None,
                 Gio.DBusCallFlags.NONE, -1, None, None, None)

    def call(_bus, sender, _path, _interface, method, parameters, invocation):
        invocation.return_value(None)
        if method == "RegisterStatusNotifierItem":
            name = parameters.unpack()[0]
            name = sender if name.startswith("/") else name
            items.append(name)
            read(name)

    def get(_bus, _sender, _path, _interface, name):
        return {
            "RegisteredStatusNotifierItems": GLib.Variant("as", items),
            "IsStatusNotifierHostRegistered": GLib.Variant("b", True),
            "ProtocolVersion": GLib.Variant("i", 0),
        }[name]

    interface = Gio.DBusNodeInfo.new_for_xml(WATCHER_XML).interfaces[0]
    bus.register_object("/StatusNotifierWatcher", interface, call, get, None)
    bus.signal_subscribe(None, "org.kde.StatusNotifierItem", None, "/StatusNotifierItem",
                         None, Gio.DBusSignalFlags.NONE,
                         lambda _bus, sender, *_: read(sender))
    Gio.bus_own_name_on_connection(bus, "org.kde.StatusNotifierWatcher",
                                   Gio.BusNameOwnerFlags.NONE, None, None)
    GLib.MainLoop().run()


def packages(count):
    """Deterministic rows shaped like `dnf5 repoquery` output."""
    pick = random.Random(45)
    stems = ["python3", "libreoffice", "kf6", "gstreamer1-plugins", "qt6-qtbase", "mesa",
             "kernel", "glibc", "systemd", "perl", "rust", "golang", "texlive", "gtk4",
             "pipewire", "NetworkManager", "llvm", "ffmpeg", "vim", "selinux-policy"]
    ends = ["", "-libs", "-devel", "-common", "-core", "-data", "-utils", "-gui"]
    repos = ["updates", "updates", "updates", "fedora",
             "copr:copr.fedorainfracloud.org:solopasha:hyprland"]
    rows = []
    for index in range(count):
        name = f"{pick.choice(stems)}-{index}{pick.choice(ends)}"
        arch = pick.choice(["x86_64", "x86_64", "noarch", "i686"])
        version = f"{pick.randrange(9)}.{pick.randrange(40)}.{pick.randrange(9)}-1.fc45"
        rows.append(f"{name}\t{arch}\t{version}\t{pick.choice(repos)}\n")
    return "".join(rows)


def flatpaks(count):
    """The answers `flatpak` gives for `count` updates, by the columns asked for."""
    refs = [(f"org.example.App{i}", f"Application {i}", f"{i}.2.0") for i in range(count)]
    return {
        "all.tsv": "".join(f"{name}\t{app}\t{version}\tstable\tx86_64\tflathub\n"
                           for app, name, version in refs),
        "pending.tsv": "".join(f"app/{app}/x86_64/stable\tflathub\n" for app, _, _ in refs),
        "installed.tsv": "".join(f"{app}/x86_64/stable\t{name}\n" for app, name, _ in refs),
    }


def catalog(path, updates, size=4900):
    """AppStream XML like Flathub's, about 54 MB, with the updates spread through it."""
    pick = random.Random(45)
    words = "a an the window file theme update package settings photo music video".split()
    paragraphs = [f"<p>{' '.join(pick.choice(words) for _ in range(60))}.</p>\n"
                  for _ in range(40)]
    step = size // max(updates, 1)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as file:
        file.write('<?xml version="1.0" encoding="UTF-8"?>\n<components version="1.0">\n')
        for index in range(size):
            app, version = f"org.example.Filler{index}", "1.0"
            if index % step == step - 1 and index // step < updates:
                app, version = f"org.example.App{index // step}", f"{index // step}.2.0"
            releases = "".join(f'<release timestamp="{1700000000 - n}" version="{version}">'
                               f"<description>{pick.choice(paragraphs)}</description></release>\n"
                               for n in range(8))
            file.write(f'<component type="desktop-application">\n<id>{app}</id>\n'
                       f"<description>{''.join(pick.sample(paragraphs, 16))}</description>\n"
                       f"<releases>\n{releases}</releases>\n"
                       f'<bundle type="flatpak">app/{app}/x86_64/stable</bundle>\n'
                       "</component>\n")
        file.write("</components>\n")


def script(path, text):
    with open(path, "w") as file:
        file.write("#!/bin/sh\n" + text)
    os.chmod(path, 0o755)


def wait_for(what, ready, seconds=30):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        found = ready()
        if found:
            return found
        time.sleep(0.1)
    raise SystemExit(f"Timed out waiting for {what}.")


class Desktop:
    """The private bus, compositor, tray host and fake package tools of one run."""

    def __init__(self, package_count, flatpak_count):
        self.processes = []
        runtime = os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir()
        # Socket paths are limited to about 100 bytes, so this stays short.
        self.root = tempfile.mkdtemp(prefix="bench-", dir=runtime)
        for name in ("bin", "config/fedora-updates-applet", "run"):
            os.makedirs(os.path.join(self.root, name), mode=0o700)
        self.fixture("packages.tsv", packages(package_count))
        for name, rows in flatpaks(flatpak_count).items():
            self.fixture(name, rows)
        catalog(f"{self.root}/flatpak-system/appstream/flathub/x86_64/active/appstream.xml",
                flatpak_count)
        self.total = package_count + flatpak_count
        script(f"{self.root}/bin/dnf5", f"""for argument; do
  case $argument in
    repoquery) exec cat {self.root}/packages.tsv ;;
    copr) echo copr.fedorainfracloud.org/atim/lazygit
          echo 'copr.fedorainfracloud.org/solopasha/hyprland (disabled)'; exit 0 ;;
    repo) exit 0 ;;
  esac
done
""")
        script(f"{self.root}/flatpak", f"""case "$*" in
  *--columns=ref,origin*) exec cat {self.root}/pending.tsv ;;
  list*) exec cat {self.root}/installed.tsv ;;
  remote-ls*) exec cat {self.root}/all.tsv ;;
  remotes*) printf 'flathub\\tFlathub\\thttps://dl.flathub.org/repo/\\tsystem\\n' ;;
esac
""")
        config = self.fixture("bus.conf", BUS_CONFIG.format(directory=f"{self.root}/run"))
        bus = self.spawn(["dbus-daemon", f"--config-file={config}", "--nofork",
                          "--print-address"], stdout=subprocess.PIPE, text=True)
        address = bus.stdout.readline().strip()

        self.env = {key: value for key, value in os.environ.items()
                    if key not in ("DISPLAY", "WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE")}
        self.env.update(
            DBUS_SESSION_BUS_ADDRESS=address,
            XDG_RUNTIME_DIR=f"{self.root}/run",
            XDG_CONFIG_HOME=f"{self.root}/config",
            FLATPAK_SYSTEM_DIR=f"{self.root}/flatpak-system",
            FLATPAK_USER_DIR=f"{self.root}/flatpak-user",
            FLATPAK_CONFIG_DIR=f"{self.root}/flatpak-config",
            XDG_SESSION_TYPE="wayland",
            XDG_CURRENT_DESKTOP="bench",
            GIO_USE_VFS="local",
            NO_AT_BRIDGE="1",
            PATH=f"{self.root}/bin:{os.environ['PATH']}",
        )
        self.spawn(["mutter", "--headless", "--virtual-monitor", "1920x1080", "--no-x11",
                    "--wayland-display", "bench"], env=self.env,
                   stderr=open(f"{self.root}/mutter.log", "w"))
        wait_for("the compositor", lambda: os.path.exists(f"{self.root}/run/bench"))
        self.env["WAYLAND_DISPLAY"] = "bench"
        self.spawn([sys.executable, "-I", os.path.abspath(__file__), "--watcher"], env=self.env)

        self.bus = Gio.DBusConnection.new_for_address_sync(
            address, Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
            | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)
        wait_for("the tray host", lambda: self.has_owner("org.kde.StatusNotifierWatcher"))
        self.input = self.call("org.gnome.Mutter.RemoteDesktop", "/org/gnome/Mutter/RemoteDesktop",
                               "org.gnome.Mutter.RemoteDesktop", "CreateSession")[0]
        self.session("Start")
        # The virtual keyboard appears with the first key, which no window then receives.
        self.press(SHIFT)

    def fixture(self, name, text):
        path = f"{self.root}/{name}"
        with open(path, "w") as file:
            file.write(text)
        return path

    def spawn(self, command, **options):
        process = subprocess.Popen(command, **options)
        self.processes.append(process)
        return process

    def call(self, name, path, interface, method, parameters=None):
        return self.bus.call_sync(name, path, interface, method, parameters, None,
                                  Gio.DBusCallFlags.NONE, 20000, None).unpack()

    def has_owner(self, name):
        return self.call("org.freedesktop.DBus", "/org/freedesktop/DBus",
                         "org.freedesktop.DBus", "NameHasOwner",
                         GLib.Variant("(s)", (name,)))[0]

    def session(self, method, parameters=None):
        self.call("org.gnome.Mutter.RemoteDesktop", self.input,
                  "org.gnome.Mutter.RemoteDesktop.Session", method, parameters)

    def press(self, *keys):
        """Presses the keys together, as a chord."""
        for state, order in ((True, keys), (False, keys[::-1])):
            for key in order:
                self.session("NotifyKeyboardKeysym", GLib.Variant("(ub)", (key, state)))
                time.sleep(0.02)

    def close(self):
        for process in reversed(self.processes):
            process.terminate()
        for process in self.processes:
            try:
                process.wait(10)
            except subprocess.TimeoutExpired:
                process.kill()
        shutil.rmtree(self.root, ignore_errors=True)


def panel_of(binary):
    """The panel program beside the applet, or None for a build that is one program."""
    path = os.path.join(os.path.dirname(os.path.realpath(binary)), "fedora-updates-applet-panel")
    return path if os.path.isfile(path) else None


class Applet:
    """One applet in the tray, and every process it starts from its own programs."""

    def __init__(self, desktop, binary):
        self.desktop = desktop
        self.binary = os.path.realpath(binary)
        self.programs = [self.binary, panel_of(binary)]
        self.log = f"{desktop.root}/applet.log"
        environment = dict(desktop.env, WAYLAND_DEBUG="client")
        desktop.spawn(["bwrap", "--dev-bind", "/", "/", "--die-with-parent",
                       "--bind", f"{desktop.root}/flatpak", "/usr/bin/flatpak",
                       self.binary, "--daemon"],
                      env=environment, stderr=open(self.log, "w"), stdout=subprocess.DEVNULL)
        self.tail, self.unread, self.attached = open(self.log, "rb"), b"", 0
        wait_for("the applet", lambda: desktop.has_owner(NAME))
        wait_for("the first check",
                 lambda: f"{desktop.total} updates" in self.ask("Status"))

    def ask(self, method):
        return self.desktop.call(NAME, PATH, NAME, method)[0]

    def pids(self):
        found = []
        for entry in os.listdir("/proc"):
            if entry.isdigit():
                try:
                    if os.readlink(f"/proc/{entry}/exe") in self.programs:
                        found.append(int(entry))
                except OSError:
                    pass
        return found

    def windows(self):
        """How many windows are open, going by the Wayland requests made."""
        opened = closed = 0
        with open(self.log, errors="replace") as log:
            for line in log:
                if ".get_toplevel(" in line or ".get_layer_surface(" in line:
                    opened += 1
                elif ("xdg_toplevel" in line or "zwlr_layer_surface" in line) \
                        and ".destroy()" in line:
                    closed += 1
        return opened - closed

    def measure(self):
        total = dict.fromkeys(
            ("rss", "peak_rss", "pss", "private_dirty", "threads", "processes", "cpu"), 0)
        for pid in self.pids():
            try:
                with open(f"/proc/{pid}/smaps_rollup") as file:
                    fields = {line.split()[0]: int(line.split()[1])
                              for line in file if line.endswith("kB\n")}
                with open(f"/proc/{pid}/status") as file:
                    status = dict(line.split(":", 1) for line in file)
                with open(f"/proc/{pid}/stat") as file:
                    stat = file.read().rsplit(")", 1)[1].split()
            except OSError:
                continue
            total["rss"] += fields["Rss:"]
            total["pss"] += fields["Pss:"]
            total["private_dirty"] += fields["Private_Dirty:"]
            total["peak_rss"] += int(status["VmHWM"].split()[0])
            total["threads"] += int(status["Threads"])
            total["processes"] += 1
            ticks = os.sysconf("SC_CLK_TCK")
            # Including children that have ended, such as closed panel processes.
            total["cpu"] += sum(map(int, stat[11:15])) * 1000 // ticks
        return total

    def frames(self):
        """How many buffers have been attached to a surface, reading only what is new, so
        that watching the log does not slow down what is being timed."""
        pattern = b".attach(wl_buffer"
        data = self.unread + self.tail.read()
        self.attached += data.count(pattern)
        # Shorter than the pattern, so a match split between two reads is counted once.
        self.unread = data[1 - len(pattern):]
        return self.attached

    def open(self):
        """Shows the panel and returns the milliseconds until its first frame."""
        before = self.frames()
        start = time.monotonic()
        self.ask("Show")
        deadline = start + 30
        while self.frames() == before:
            if time.monotonic() > deadline:
                raise SystemExit("Timed out waiting for the panel.")
            time.sleep(0.002)
        elapsed = round((time.monotonic() - start) * 1000)
        wait_for("the panel", lambda: self.windows() == 1)
        return elapsed

    def check(self):
        self.ask("Check")
        wait_for("the check", lambda: "Checking for updates" not in self.ask("Status"))

    def dismiss(self, keys):
        for _ in range(keys):
            self.desktop.press(ESCAPE)
            time.sleep(0.3)
        wait_for("the panel to close", lambda: self.windows() == 0)


def peak_of(desktop, binary, *arguments):
    """Peak RSS in kB of one short run, the median of five."""
    peaks = []
    for _ in range(5):
        done = subprocess.run(["/usr/bin/time", "-f", "%M", binary, *arguments],
                              env=desktop.env, capture_output=True, text=True, check=True)
        peaks.append(int(done.stderr.split()[-1]))
    return statistics.median_low(peaks)


def settle_on_disk(binary):
    """Pages not yet written back count as private dirty, and on tmpfs they never are."""
    path = os.path.realpath(binary)
    with open("/proc/self/mountinfo") as file:
        mounts = [line.split() for line in file]
    mount = max((m for m in mounts if path.startswith(m[4].rstrip("/") + "/")),
                key=lambda m: len(m[4]))
    if mount[mount.index("-") + 1] == "tmpfs":
        raise SystemExit(f"{binary} is on tmpfs, which inflates its memory. Copy it to a disk.")
    with open(path, "rb") as file:
        os.fsync(file.fileno())


def run(binary, options):
    for program in filter(None, (binary, panel_of(binary))):
        settle_on_disk(program)
    desktop = Desktop(options.packages, options.flatpaks)
    try:
        applet = Applet(desktop, binary)
        states = {}

        def note(state, settle=3.0):
            time.sleep(settle)
            states[state] = applet.measure()

        note("tray, idle")
        states["--status command"] = {"rss": peak_of(desktop, binary, "--status")}
        first = applet.open()
        note("panel open")
        states["panel open"]["open_ms"] = first
        desktop.press(CONTROL, COMMA)
        note("settings open", 2.0)
        applet.dismiss(2)
        note("panel closed")
        reopens = []
        for _ in range(options.cycles):
            reopens.append(applet.open())
            time.sleep(1.0)
            applet.dismiss(1)
            time.sleep(0.5)
        note(f"closed, {options.cycles} reopens")
        states[f"closed, {options.cycles} reopens"]["open_ms"] = statistics.median_low(reopens)
        for _ in range(options.checks):
            applet.check()
        note(f"then {options.checks} checks")
        applet.ask("Quit")
        return states
    finally:
        if options.keep_log:
            shutil.copy(f"{desktop.root}/applet.log", options.keep_log)
        desktop.close()


def median(runs):
    return {state: {key: statistics.median_low([one[state][key] for one in runs])
                    for key in runs[0][state]}
            for state in runs[0]}


def report(names, results, sizes, panel_sizes):
    width = max(12, *(len(name) for name in names))
    print(f"\n{'':34}" + "".join(f"{name:>{width + 2}}" for name in names))

    def row(label, values, unit):
        print(f"{label:34}" + "".join(f"{value + unit:>{width + 2}}" for value in values))

    row("applet on disk", [f"{size / 1e6:.1f}" for size in sizes], " MB")
    row("panel program on disk",
        [f"{size / 1e6:.1f} MB" if size else "-" for size in panel_sizes], "")
    for state in results[0]:
        print(state)
        for key, label, unit in (("open_ms", "first frame after Show", " ms"),
                                 ("private_dirty", "private dirty", " MB"), ("pss", "PSS", " MB"),
                                 ("rss", "RSS", " MB"), ("peak_rss", "peak RSS of live processes", " MB"),
                                 ("threads", "threads", ""),
                                 ("processes", "processes", ""), ("cpu", "CPU time so far", " ms")):
            if key not in results[0][state]:
                continue
            values = [result[state][key] for result in results]
            row("  " + label, [f"{v / 1000:.1f}" if unit == " MB" else str(v) for v in values], unit)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binaries", nargs="+")
    parser.add_argument("--runs", type=int, default=3, help="runs per binary, median reported")
    parser.add_argument("--packages", type=int, default=300)
    parser.add_argument("--flatpaks", type=int, default=10)
    parser.add_argument("--cycles", type=int, default=10, help="extra open and close cycles")
    parser.add_argument("--checks", type=int, default=30, help="further checks at the end")
    parser.add_argument("--json", help="also write the results here")
    parser.add_argument("--keep-log", help="copy the applet's stderr here")
    options = parser.parse_args()
    for tool in ("mutter", "bwrap", "dbus-daemon"):
        if not shutil.which(tool):
            raise SystemExit(f"{tool} is needed.")
    names, results, sizes, panel_sizes = [], [], [], []
    for argument in options.binaries:
        label, _, binary = argument.rpartition("=")
        runs = []
        for index in range(options.runs):
            print(f"{binary}: run {index + 1} of {options.runs}", file=sys.stderr)
            runs.append(run(binary, options))
        names.append(label or os.path.basename(binary))
        results.append(median(runs))
        sizes.append(os.path.getsize(binary))
        panel = panel_of(binary)
        panel_sizes.append(panel and os.path.getsize(panel))
    report(names, results, sizes, panel_sizes)
    if options.json:
        with open(options.json, "w") as file:
            json.dump(dict(zip(names, results)), file, indent=2)


if __name__ == "__main__":
    watcher() if sys.argv[1:] == ["--watcher"] else main()
