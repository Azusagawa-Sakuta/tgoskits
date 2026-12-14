"""Audit the published observations offline. This script never talks to a board."""
import csv
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def table(path):
    return list(csv.DictReader(read(path).splitlines()))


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


def concurrent():
    for tag in ("newsa", "newtb", "duala", "dualb", "confirma", "confirmb"):
        count, submissions = (40, 2000) if tag.endswith("a") else (800, 1600)
        rows = frames(tag, count)
        check(all(r[5] == (3588000 if count == 40 else 2002) for r in rows), tag)
        logs = [r for r in table(f"{tag}.csv") if int(r["iter"]) >= 0]
        check(all(r["rc"] == r["err"] == "0" for r in logs), f"ioctl {tag}")
        check(sum(r["cmd"] == "c0686441" for r in logs) == submissions, tag)
    for tag in ("dual", "confirm"):
        a = frames(f"{tag}a", 40)
        b = frames(f"{tag}b", 800)
        overlap = sum(max(0, min(i[3], j[3]) - max(i[2], j[2])) for i in a for j in b)
        check(overlap > 0, f"userspace overlap {tag}")
        captured = table(f"{tag}-kernel.csv")
        check(captured and all(int(x["end_ns"]) <= int(y["enter_ns"])
                               for x, y in zip(captured, captured[1:])), f"kernel {tag}")
        print(f"7         {tag}: 840/840, rknn_run overlap {overlap / 1e6:.3f} ms")


if __name__ == "__main__":
    concurrent()
