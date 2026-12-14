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


def hotplug():
    samples = table("first-frames.csv")
    check([r["usb"] for r in samples] == ["002", "002", "002", "003", "004"], "USB order")
    for key in ("pid", "sha256"):
        check(len({r[key] for r in samples}) == 5, key)
    check(all(float(r["changed_percent"]) > 10 for r in samples[1:]), "reported scene changes")
    check([r["sample"] for r in samples] == ["new", "open1", "open2", "hotfix1", "hotfix2"], "order")
    for r in samples[1:]:
        check(0 < int(r["stream_ms"]) <= int(r["process_ms"]) <= 249, "timing")
    print("PASS two reopens and two camera reattachments")


if __name__ == "__main__":
    hotplug()
