#!/usr/bin/env python3
"""Peak memory and time of the commands one update check runs, before and after.

    python3 benchit/check.py [--runs N]

Runs the real `dnf5` and `flatpak`, which only read, and confirms that the new commands
list the same updates as the old ones. "Before" is commit 243dbcc.
"""

import argparse
import os
import statistics
import subprocess
import time

DNF = ["dnf5", "--quiet", "--assumeno", "--color=never"]
QUERY = ["--setopt=*.skip_if_unavailable=False", "repoquery", "--upgrades", "--latest-limit=1",
         "--queryformat=%{name}\\t%{arch}\\t%{evr}\\t%{repoid}\\n"]
REMOTE_LS = ["flatpak", "remote-ls", "--updates"]

COMMANDS = {
    "dnf5, before": (DNF + QUERY, {"LC_ALL": "C"}),
    "dnf5, after": (DNF + ["--setopt=optional_metadata_types="] + QUERY,
                    {"LC_ALL": "C", "MALLOC_ARENA_MAX": "1"}),
    "flatpak, before": (REMOTE_LS + ["--columns=name,application,version,branch,arch,origin"], {}),
    "flatpak, after: remote-ls": (REMOTE_LS + ["--columns=ref,origin,commit"], {}),
    "flatpak, after: list": (["flatpak", "list", "--all", "--columns=ref,origin,name,options"], {}),
}


def run(command, extra, *before):
    env = {**os.environ, "LC_ALL": "C.UTF-8", **extra}
    return subprocess.run([*before, *command], env=env, capture_output=True, text=True,
                          check=True)


def measure(command, extra, runs):
    """Median peak RSS in kB and seconds. One run first warms the caches."""
    run(command, extra)
    peaks, times = [], []
    for _ in range(runs):
        start = time.monotonic()
        done = run(command, extra, "/usr/bin/time", "-f", "%M")
        times.append(time.monotonic() - start)
        peaks.append(int(done.stderr.split()[-1]))
    return statistics.median_low(peaks), statistics.median_low(times), done.stdout


def rows(text):
    return sorted(set(filter(None, text.splitlines())))


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--runs", type=int, default=3)
    runs = parser.parse_args().runs
    results = {name: measure(*COMMANDS[name], runs) for name in COMMANDS}

    print(f"{'command':28}{'peak RSS':>12}{'time':>9}")
    for name, (peak, seconds, _) in results.items():
        print(f"{name:28}{peak / 1000:>9.1f} MB{seconds:>7.2f} s")

    before, after = (
        rows(run([part.replace("--upgrades", "--available") for part in command], extra).stdout)
        for command, extra in (COMMANDS["dnf5, before"], COMMANDS["dnf5, after"]))
    # Every package rather than the upgrades, which there may be none of.
    print(f"\ndnf5 lists the same {len(before)} available packages: {before == after}")
    old = {(f[1], f[4], f[3], f[5]) for f in (r.split("\t") for r in
           rows(results["flatpak, before"][2]))}
    new = set()
    for row in rows(results["flatpak, after: remote-ls"][2]):
        ref, origin, _ = row.split("\t")
        _, app, arch, branch = ref.split("/")
        new.add((app, arch, branch, origin))
    print(f"flatpak lists the same {len(old)} updates: {old == new}")


if __name__ == "__main__":
    main()
