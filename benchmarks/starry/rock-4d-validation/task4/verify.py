"""Audit the published observations offline. This script never talks to a board."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def check(condition, name):
    if not condition:
        raise ValueError(name)


def check_sticky(log):
    lines = log.splitlines()
    for line in lines:
        check(not line.lstrip().startswith("FAIL:"), f"final-probes: {line}")

    # A denied operation and the state of its operands are separate observations.
    for message in (
        "sticky directory protects a file owned by another user",
        "sticky unlink leaves the victim unchanged",
        "sticky directory protects rename of another user's file",
        "sticky rename leaves the source unchanged",
        "sticky directory protects another user's directory",
        "sticky rename protects an existing target owned by another user",
        "failed sticky replacement leaves both entries unchanged",
        "file owner can unlink its own sticky entry",
    ):
        count = lines.count(f"PASS: {message}")
        check(count == 1, f"final-probes: expected one PASS for {message!r}, found {count}")


def abi():
    records = {}
    for section in read("receipts.txt").strip().split("\n\n"):
        tag, log = section.split("\n", 1)
        check(tag not in records, f"duplicate section: {tag}")
        records[tag] = log
    check_sticky(records["final-probes"])
    for tag, delta in (("final-shm", 0), ("final-udp", 1908388)):
        log = records[tag]
        check("1777 /dev/shm" in log and "image-rc=0" in log, tag)
        for role in ("listener", "talker"):
            check(f"role={role} uid=65534" in log, tag)
        check(re.findall(r"RX verified frame=(\d+) bytes=230400", log) == list("12345678"), tag)
        counters = [list(map(int, line.split()[1:])) for line in log.splitlines()
                    if line.strip().startswith("lo:")]
        check(len(counters) == 2 and all(counters[1][k] - counters[0][k] == delta
                                          for k in (0, 8)), f"{tag} loopback")
    print("PASS task 4: checked archived results")


if __name__ == "__main__":
    try:
        abi()
    except (OSError, KeyError, ValueError) as error:
        raise SystemExit(f"FAIL task 4: {error}")
