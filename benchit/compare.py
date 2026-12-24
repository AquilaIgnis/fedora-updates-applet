#!/usr/bin/env python3
"""For comparing builds: what applet.py does not tell apart.

    /usr/bin/python3 -I benchit/compare.py LABEL=BINARY... [--rounds N]

- Memory of the panel process while its window is open.
- Resident memory of the idle applet by mapping, with the binary first dropped from the page
  cache, as after a boot.
- Show to first frame: cold, with what the applet does not map dropped again, the installed fonts
  included, then warm.
- CPU time of all the panel's threads for each frame while the list scrolls, from schedstat,
  which counts nanoseconds.

The binaries take turns, so a busy moment does not fall on one of them only. It runs in the
same private desktop as applet.py and needs the same tools.
"""

import argparse
import collections
import os
import re
import statistics
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.dont_write_bytecode = True  # Keeps __pycache__ out of benchit/.
from applet import Applet, Desktop, panel_of, settle_on_disk  # noqa: E402

PAGE_UP, PAGE_DOWN = 0xFF55, 0xFF56
# The start of a mapping in smaps: its permissions and, after the inode, its path.
MAPPING = re.compile(r"^[0-9a-f]+-[0-9a-f]+ (\S{4}) \S+ \S+ \S+\s*(.*)$")
MAPPINGS = ("binary code", "binary read-only", "binary data", "libraries",
            "heap, stacks, anonymous", "other")


def font_files():
    listed = subprocess.run(["fc-list", "--format", "%{file}\n"], capture_output=True, text=True,
                            check=True).stdout
    return sorted(set(listed.splitlines()))


def drop_from_cache(binary):
    """The applet, the panel program beside it and every installed font. Pages some process has
    mapped stay."""
    programs = [program for program in (binary, panel_of(binary)) if program]
    for program in programs:
        settle_on_disk(program)
    for path in programs + font_files():
        descriptor = os.open(path, os.O_RDONLY)
        os.posix_fadvise(descriptor, 0, 0, os.POSIX_FADV_DONTNEED)
        os.close(descriptor)


def resident(pid, binary):
    """kB of resident, proportional and private dirty memory, by kind of mapping."""
    totals = collections.Counter()
    kind = "other"
    with open(f"/proc/{pid}/smaps") as file:
        for line in file:
            mapping = MAPPING.match(line)
            if mapping:
                permissions, path = mapping.groups()
                if path == binary:
                    kind = {"r-x": "binary code", "rw-": "binary data"}.get(
                        permissions[:3], "binary read-only")
                elif ".so" in path:
                    kind = "libraries"
                elif not path or path == "[heap]" or path.startswith("[stack"):
                    kind = "heap, stacks, anonymous"
                else:
                    kind = "other"
                continue
            key, _, value = line.partition(":")
            if key in ("Rss", "Pss", "Private_Dirty"):
                totals[key, kind] += int(value.split()[0])
                totals[key, "total"] += int(value.split()[0])
    return totals


def cpu_ns(pid):
    total = 0
    for task in os.listdir(f"/proc/{pid}/task"):
        with open(f"/proc/{pid}/task/{task}/schedstat") as file:
            total += int(file.read().split()[0])
    return total


def run(binary, options):
    desktop = Desktop(300, 10)
    try:
        drop_from_cache(binary)
        applet = Applet(desktop, binary)
        time.sleep(3)
        (idle,) = applet.pids()
        memory = resident(idle, binary)

        drop_from_cache(binary)
        first = applet.open()
        (panel,) = set(applet.pids()) - {idle}
        time.sleep(3)
        opened = resident(panel, panel_of(binary) or binary)
        frames, start = applet.frames(), cpu_ns(panel)
        for index in range(options.presses):
            desktop.press(PAGE_DOWN if (index // 25) % 2 == 0 else PAGE_UP)
        time.sleep(1)
        drawn, used = applet.frames() - frames, cpu_ns(panel) - start
        if not drawn:
            raise SystemExit("The list did not scroll.")
        applet.dismiss(1)

        reopens = []
        for _ in range(options.reopens):
            time.sleep(0.5)
            reopens.append(applet.open())
            time.sleep(0.5)
            applet.dismiss(1)
        applet.ask("Quit")
        return {"memory": memory, "panel": opened, "first": first, "reopens": reopens, "frame": used / drawn / 1e6}
    finally:
        desktop.close()


def report(names, results):
    width = max(10, *(len(name) for name in names))

    def row(label, values):
        print(f"{label:34}" + "".join(f"{value:>{width + 2}}" for value in values))

    print()
    row("", names)
    for key, title in (("Rss", "idle resident, kB"), ("Private_Dirty", "idle private dirty, kB")):
        print(title)
        for kind in (*MAPPINGS, "total"):
            row("  " + kind,
                [statistics.median_low([one["memory"][key, kind] for one in results[name]])
                 for name in names])
    print("panel")
    for key, title in (("Private_Dirty", "private dirty"), ("Pss", "PSS"), ("Rss", "resident")):
        row(f"  {title} while open, kB",
            [statistics.median_low([one["panel"][key, "total"] for one in results[name]])
             for name in names])
    row("  private dirty, lowest and highest",
        [f"{min(v)}-{max(v)}" for v in
         ([one["panel"]["Private_Dirty", "total"] for one in results[name]] for name in names)])
    row("  first frame, cold, ms",
        [statistics.median_low([one["first"] for one in results[name]]) for name in names])
    row("  first frame, warm, ms",
        [statistics.median_low([ms for one in results[name] for ms in one["reopens"]])
         for name in names])
    row("  CPU for each frame, ms",
        [f"{statistics.median(one['frame'] for one in results[name]):.3f}" for name in names])


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binaries", nargs="+", metavar="LABEL=BINARY")
    parser.add_argument("--rounds", type=int, default=5, help="runs per binary, median reported")
    parser.add_argument("--presses", type=int, default=300, help="scroll steps in each run")
    parser.add_argument("--reopens", type=int, default=5, help="warm openings in each run")
    options = parser.parse_args()
    binaries = {}
    for argument in options.binaries:
        label, _, binary = argument.rpartition("=")
        binaries[label or os.path.basename(binary)] = os.path.realpath(binary)
    results = {name: [] for name in binaries}
    for index in range(options.rounds):
        for name, binary in binaries.items():
            print(f"{name}: run {index + 1} of {options.rounds}", file=sys.stderr)
            results[name].append(run(binary, options))
    report(list(binaries), results)


if __name__ == "__main__":
    main()
