"""Audit the published observations offline. This script never talks to a board."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def check(condition, name):
    if not condition:
        raise ValueError(name)


def frames(tag, n):
    data = read(tag + ".txt")
    records = [list(map(int, l.split()[1:])) for l in data.splitlines() if l.startswith("R ")]
    rows = [r for r in records if r[0] >= 0]
    check([r[0] for r in rows] == list(range(n)), f"frame order {tag}")
    check(all(r[6] == 1 and r[1] <= r[2] < r[3] <= r[4] for r in rows), tag)
    check("END fail=0 mismatch=0" in data and "retry=0" in data, tag)
    return rows


def dvfs():
    frames("base", 30)
    check(read("base-state.txt").count("ret=0 after=800000000,800000") == 3,
          "fixed OPP readbacks")
    frames("mixa", 40)
    frames("mixb", 800)
    trace = read("transitions.txt")
    invalid = "op=invalid before=700000000,775000 ret=-22 after=700000000,775000"
    check(trace.count(invalid) == 2, "invalid OPP")
    order = ["write rail uv=800000 selector=48", "readback hz=700000000 uv=800000",
             "write clock hz=800000000", "readback hz=800000000 uv=800000",
             "write clock hz=700000000", "readback hz=700000000 uv=800000",
             "write rail uv=775000 selector=44", "readback hz=700000000 uv=775000"]
    sections = trace.split("RUN ")[1:]
    expected = [f"{group} {task}" for group in ("initial", "repeat")
                for task in ("loop1", "loop2", "loop3", "recovery")]
    check([s.splitlines()[0] for s in sections] == expected, "OPP run order")
    for run in sections:
        title = run.splitlines()[0]
        check(re.findall(r"rknpu opp (.*)", run) == order, title)
        check(re.findall(r"op=get .*ret=0 after=([\d,]+)", run) ==
              ["700000000,775000", "800000000,800000", "700000000,775000"], title)
        frames(title.replace(" ", "/"), 30)
    print("8         8 transitions, 240/240 equal frames, 2 rejected invalid settings, 840 regression frames")


if __name__ == "__main__":
    dvfs()
