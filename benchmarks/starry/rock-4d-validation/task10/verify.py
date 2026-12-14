"""Audit the published observations offline. This script never talks to a board."""
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def check(condition, name):
    if not condition:
        raise ValueError(name)


def link_test():
    link = read("receipts.txt")
    check(link.index("link down") < link.index("link up (1000 Mbps, full)"), "link order")
    for side in ("BOARD", "PC"):
        check(f"{side} rx=256 tx=256 missing=0 dup=0 bad=0" in link, side)
    print("PASS 1 Gbps full duplex, 256 UDP packets both ways")


if __name__ == "__main__":
    link_test()
