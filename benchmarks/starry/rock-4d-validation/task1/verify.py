"""Audit the published observations offline. This script never talks to a board."""
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def check(condition, name):
    if not condition:
        raise ValueError(name)


def abi():
    records = dict(s.split("\n", 1) for s in read("receipts.txt").strip().split("\n\n"))
    check("rc=2\n700 outer" in records["before-tar"], "tar regression")
    check("rc=0\n750 outer\n700 outer/inner" in records["final-tar"], "tar result")
    print("PASS task 1: checked archived results")


if __name__ == "__main__":
    abi()
