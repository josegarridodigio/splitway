#!/usr/bin/env python3
"""Finds in the log of a GNOME Shell the problems that are ours.

  shell-problems.py <log>      exits 1 if there are any

An error of JavaScript comes with the files it went through. One that went
through none of ours is the shell's own: it is shown, and does not count.
"""
import re
import sys

OURS = re.compile(r"splitway", re.I)
ERROR = re.compile(r"JS (ERROR|WARNING)")
# These say nothing about who caused them, so they always count.
ALWAYS = re.compile(r"Splitway(?! test driver)|St-CRITICAL|Clutter-CRITICAL|Gjs-CRITICAL.*(disposed|finalized)")
FRAME = re.compile(r"^\S*@\S+:\d+:\d+")


def problems(lines):
    """Yields (ours, text) for each one."""
    for number, line in enumerate(lines):
        if ERROR.search(line):
            block = [line]
            for frame in lines[number + 1:]:
                if not FRAME.match(frame):
                    break
                block.append(frame)
            # Without frames there is no telling, so it counts.
            ours = len(block) == 1 or any(OURS.search(part) for part in block)
            yield ours, "\n".join(block)
        elif ALWAYS.search(line):
            yield True, line


def main():
    with open(sys.argv[1], encoding="utf-8", errors="replace") as log:
        found = list(problems(log.read().splitlines()))
    for ours, text in found:
        print(text if ours else f"(of the shell itself) {text}")
    sys.exit(any(ours for ours, _ in found))


if __name__ == "__main__":
    main()
