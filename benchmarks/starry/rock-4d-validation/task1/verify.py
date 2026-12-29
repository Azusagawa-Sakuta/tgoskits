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


def reviewed(filename):
    chunks = read(filename).strip().split("\n\n")
    records = dict(section.split("\n", 1) for section in chunks[1:])
    check(len(chunks) == 9 and len(records) == 8, "expected eight distinct sections")
    opens = [
        "both O_CREAT callers open the named inode in all 12 rounds",
        "O_EXCL rejects the existing regular file",
        "NO_XDEV starts an absolute path at the process root",
        "NO_XDEV rejects leaving procfs through a relative parent",
    ]
    fds = ["/proc/self/fd/+3 -> ENOENT", "/proc/self/fd/03 -> ENOENT",
           "proc fd chmod updates the original inode",
           "real /dev/fd/3 reopens and updates the unlinked inode",
           "ordinary /dev/fd/3 changes only the named file"]
    for scenario in ("open1", "fd1"):
        prior = records[f"[before {scenario}]"]
        check("FAIL:" in prior and prior.endswith("CMD_DONE1"), "before " + scenario)
        expected = opens if scenario == "open1" else fds
        baseline = records[f"[linux {scenario}]"].splitlines()
        for message in expected:
            check(baseline.count("PASS: " + message) == 1, message)
        check(all(line.startswith("PASS: ") or line == "NIX_OPENAT2_RESOLVE_PASSED"
                  for line in baseline), "Linux " + scenario)
        trial = records[f"[trial {scenario}]"].splitlines()
        check(trial == baseline + ["CMD_DONE0"], "Linux/board mismatch " + scenario)
    check("FAIL: O_CREAT round " in records["[before open1]"], "creation race")
    check("errno=18" in records["[before open1]"], "absolute EXDEV")
    probe = records["[trial probe1]"].splitlines()
    check(sum(line.startswith("PASS ") for line in probe) == 4 and
          len(probe) == 6 and probe[-2:] == ["EXTRA_ABI_FAILURES=0", "CMD_DONE0"], "fchmodat2")
    check(records["[trial tar]"].splitlines() == [
        "tar (GNU tar) 1.34", "rc=0", "750 outer", "700 outer/inner", "CMD_DONE0",
    ], "GNU tar extraction")
    print(f"PASS task 1 ({filename}): Linux, prior failure, RAM trial and GNU tar")


if __name__ == "__main__":
    abi()
    reviewed("review.txt")
    reviewed("live15.txt")
