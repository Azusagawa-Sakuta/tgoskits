"""Audit raw compare.sh and cycle.sh data, or replay the published kernel events."""
import argparse
import hashlib
from pathlib import Path
import re

from verify import HIGH, LOW, ROOT, check, compare, point, workload


def transitions(paths):
    """Keep only measured load decisions and the actual writes and readbacks."""
    events = []
    for path in paths:
        text = path.read_text(encoding="utf-8", errors="replace")
        for line in re.sub(r"\x1b\[[0-9;]*m", "", text).splitlines():
            if "rknpu load " in line or "rknpu opp " in line:
                events.append(line.strip())
    up = ["write rail uv=800000 selector=48", "readback hz=700000000 uv=800000",
          "write clock hz=800000000", "readback hz=800000000 uv=800000"]
    down = ["write clock hz=700000000", "readback hz=700000000 uv=800000",
            "write rail uv=775000 selector=44", "readback hz=700000000 uv=775000"]
    check(len(events) >= 55 and len(events) % 10 == 5, "incomplete transition history")
    last = -1
    for i in range(0, len(events), 5):
        match = re.search(r"rknpu load t_ns=(\d+) core_busy_ns=\[(\d+), (\d+)\] "
                          r"window_ns=(\d+) target_hz=(\d+)$", events[i])
        check(match, events[i])
        now, a, b, window, hz = map(int, match.groups())
        check(now > last and 100_000_000 <= window and max(a, b) <= window, events[i])
        last = now
        if i % 10:
            check(hz == 800_000_000 and 10 * max(a, b) >= window, events[i])
            expected = up
        else:
            check(hz == 700_000_000 and a == b == 0, events[i])
            expected = down
        check([s.partition("rknpu opp ")[2] for s in events[i+1:i+5]] == expected,
              f"unsafe or incomplete transition at {now}")
    return events


def frames(root, tag, model, count, mode):
    """Check each model output, copy-back count, selected mask and driver failures."""
    mask, size = (1, 3588000) if model == "A" else (2, 2002)
    lines, rows = workload(root, tag, size)
    meta, = [s for s in lines if s.startswith("META ")]
    check(meta.split()[1] == tag and meta.split()[3:] == [model, str(mask), str(count), mode], tag)
    n = len(rows)
    check(mode == "soak" or n == count, f"{tag} incomplete replay")
    begin, end = [line for line in lines if line.startswith(("STATS begin ", "STATS end "))]
    check(begin.startswith("STATS begin ") and end.startswith("STATS end "), tag)
    first = list(map(int, begin.split()[2:]))
    last = list(map(int, end.split()[2:]))
    jobs = sum(row[7] for row in rows)
    check(len(first) == len(last) == 29 and last[11] == mask, f"{tag} monitor mask")
    check(all(last[i] - first[i] == jobs for i in (4, 10, 16, 17, 28)), f"{tag} submits")
    check(not any(last[i] for i in (1, 3, 5, 7, 9, 14, 15, 18, 19, 20, 21, 22)), f"{tag} errors")
    start, stop = rows[0][1], rows[-1][4]
    p95 = sorted(r[4] - r[1] for r in rows)[(95 * n - 1) // 100]
    print(meta, begin, end, lines[-1], sep="\n")
    print(f"{tag} first_ns={start} last_ns={stop} submits={jobs} "
          f"fps={n*1e9/(stop-start):.3f} p95_ms={p95/1e6:.3f}")
    print(hashlib.sha256((root / (tag + ".log")).read_bytes()).hexdigest(), tag + ".log")
    return start, stop


def cycle(root, i, previous):
    idle = point(root, f"idle{i}", LOW)
    active = point(root, f"active{i}", HIGH)
    final = point(root, f"final{i}", LOW)
    start, stop = frames(root, f"single{i}", "A", 60, "run")
    check(previous < idle <= start <= active <= stop < final, f"cycle {i} sample timing")
    return final


def audit(root, repeat):
    inputs = (root / "inputs.sha256").read_bytes()
    check(inputs == (repeat / "inputs.sha256").read_bytes(), "different inputs or references")
    for line in inputs.decode().splitlines():
        digest, name = line.split(maxsplit=1)
        print(digest, Path(name).name)
    activation = (root / "start.opp").read_text().strip()
    check(re.fullmatch(r"OPP t=\d+\.\d{9} op=start " +
                       f"before={HIGH} ret=800000000 after={HIGH}", activation), "activation")
    print(activation)
    print((root / "guard.log").read_text().strip())
    compare(root)
    for phase in ("fixed", "dynamic"):
        for model in ("A", "B"):
            frames(root, phase + model.lower(), model, 60, "soak")
    _, previous = frames(root, "recovery", "A", 30, "run")
    for i in range(1, 4):
        previous = cycle(repeat, i, previous)
    print("PASS three single-core cycles with matching reference and in-run readback")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trial", type=Path, nargs="?", help="directory with raw comparison files")
    parser.add_argument("--repeat", type=Path, help="separate directory for cycle.sh files")
    parser.add_argument("--console", type=Path, nargs="+", help="ordered console logs for both phases")
    args = parser.parse_args()
    if args.trial:
        audit(args.trial, args.repeat or args.trial)
    if args.console or not args.trial:
        records = transitions(args.console or [ROOT / "board-a" / "transitions.txt"])
        print("\n".join(records))
        print(f"PASS {len(records)//5} ordered transitions")
