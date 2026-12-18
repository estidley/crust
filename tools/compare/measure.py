"""Measures speed and memory of both versions of Crust, for the README and the design notes.

The browsers take turns, one at a time, each with a fresh profile and a window of
1280 by 900. Every sample ends up in docs/measurements.json. chart.py draws them.
"""

import argparse
import ctypes
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes
from datetime import date
from pathlib import Path

from compare import BROWSERS, CHROMIUM_OPTIONS, REPO, Server, family, find_window, own_memory, stop

RESULTS = REPO / "docs/measurements.json"
# Name in the results, and the address. The last one is a page of compare.py.
SITES = {
    "example.com": "https://example.com",
    "Hacker News": "https://news.ycombinator.com",
    "The Rust book": "https://doc.rust-lang.org/book/",
    "A GitHub page": "https://github.com/DioxusLabs/blitz",
    "A page with workers": "worker",
}
LONGEST_WAIT = 60
# How long a site may load before its memory counts, in seconds.
LOADING = 15


def open_page(server, name, program, address):
    """Opens a page. Says when the window was there, what the page reported, and who to stop."""
    server.reports.clear()
    profile = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
    options = CHROMIUM_OPTIONS if name == "chromium" else []
    url = address if "://" in address else f"{server.site}/{address}.html"
    command = [program, f"--user-data-dir={profile.name}", *options, url]
    started = time.perf_counter()
    process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    # Looking for other processes takes long, and the window belongs to the first one.
    while (window := find_window({process.pid})) is None:
        if process.poll() is not None or time.perf_counter() - started > LONGEST_WAIT:
            sys.exit(f"{name} didn't open a window.")
        time.sleep(0.001)
    opened = time.perf_counter() - started
    no_focus = 0x14
    place = (None, 60, 60, 1280, 900, no_focus)
    ctypes.windll.user32.SetWindowPos(wintypes.HWND(window), *place)
    return profile, process, started, opened * 1000


def wait_for_report(server, name, started):
    while not server.reports:
        if time.perf_counter() - started > LONGEST_WAIT:
            sys.exit(f"The page sent no report in {name}.")
        time.sleep(0.005)
    at, text = server.reports[0]
    return (at - started) * 1000, text


def close(profile, process):
    stop(family(process))
    profile.cleanup()
    time.sleep(1)


def speed(server, name, program):
    profile, process, started, opened = open_page(server, name, program, "speed")
    ready, report = wait_for_report(server, name, started)
    close(profile, process)
    parts = json.loads(report)
    return {
        "Window opens": round(opened),
        "First page is done": round(ready),
        "Script test": round(sum(parts.values()), 1),
        "parts": parts,
    }


def memory(server, name, program, address):
    profile, process, started, _ = open_page(server, name, program, address)
    if "://" in address:
        time.sleep(LOADING)
    else:
        wait_for_report(server, name, started)
        time.sleep(3)
    members = family(process)
    used = own_memory(members) if members else None
    close(profile, process)
    return used


def memory_round(server, name, program, address):
    """A round in which the browser closed early doesn't count, and is taken again."""
    for _ in range(3):
        used = memory(server, name, program, address)
        if used:
            return used
        print(f"{name} closed before its memory on {address} could be read. Again.")
    sys.exit(f"{name} keeps closing on {address}.")


def middle(samples):
    return {"middle": round(statistics.median(samples)), "samples": samples}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--rounds", type=int, default=15, help="for speed (default: 15)")
    parser.add_argument("--memory-rounds", type=int, default=3, help="for each page (default: 3)")
    for name, program in BROWSERS.items():
        parser.add_argument(f"--{name}", type=Path, default=program, help=f"default: {program}")
    chosen = parser.parse_args()
    programs = {name: getattr(chosen, name) for name in BROWSERS}
    for name, program in programs.items():
        if not program.is_file():
            sys.exit(f"There is no {program}. Build it, or say where it is with --{name}.")
    server = Server()
    threading.Thread(target=server.serve_forever, daemon=True).start()

    for name, program in programs.items():
        speed(server, name, program)  # The first start is slower, so it doesn't count.
    times = {name: [] for name in programs}
    for _ in range(chosen.rounds):
        for name, program in programs.items():
            times[name].append(speed(server, name, program))
    used = {site: {name: [] for name in programs} for site in SITES}
    for site, address in SITES.items():
        for _ in range(chosen.memory_rounds):
            for name, program in programs.items():
                used[site][name].append(memory_round(server, name, program, address))

    def by_version(pick):
        return {name: middle([pick(sample) for sample in times[name]]) for name in programs}

    names = ["Window opens", "First page is done", "Script test"]
    results = {
        "date": date.today().isoformat(),
        "system": f"Windows {platform.version()}",
        "milliseconds": {what: by_version(lambda sample: sample[what]) for what in names},
        "parts of the script test": {
            part: by_version(lambda sample: sample["parts"][part])
            for part in times["rust"][0]["parts"]
        },
        "megabytes": {
            site: {name: middle(samples) for name, samples in versions.items()}
            for site, versions in used.items()
        },
    }
    text = json.dumps(results, indent=2)
    RESULTS.write_text(shorter(text) + "\n", encoding="utf8", newline="\n")
    for kind in ("milliseconds", "parts of the script test", "megabytes"):
        for what, versions in results[kind].items():
            row = ", ".join(
                f"{name} {found['middle']} ({min(found['samples'])} to {max(found['samples'])})"
                for name, found in versions.items()
            )
            print(f"{what}: {row}")


def shorter(text):
    """Puts each list of numbers on one line."""
    lines, inside = [], False
    for line in text.splitlines():
        if inside:
            lines[-1] += line.strip() + (" " if line.endswith(",") else "")
            inside = not line.strip().startswith("]")
        else:
            lines.append(line)
            inside = line.endswith("[")
    return "\n".join(line.rstrip() for line in lines)


if __name__ == "__main__":
    if os.name != "nt":
        sys.exit("Crust runs on Windows only for now.")
    main()
