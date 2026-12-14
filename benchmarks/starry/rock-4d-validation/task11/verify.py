"""Audit the published observations offline. This script never talks to a board."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def check(condition, name):
    if not condition:
        raise ValueError(name)


def camera():
    checks = read("verify.txt")
    check(checks.count("640x480") == 3 and "TASK11_ARTIFACTS_OK" in checks, "UVC")
    check(len(set(re.findall(r"sha256=([0-9a-f]{64})", checks))) == 3, "three distinct images")
    for prefix, changed in (("board_before_vs_after", True), ("board_after_vs_linux", False)):
        row, = [s for s in checks.splitlines() if s.startswith(prefix + " ")]
        part, total, fraction = re.search(r"gt20=(\d+)/(\d+) fraction=([.\d]+)", row).groups()
        check(int(total) == 640 * 480 and 0 <= int(part) <= int(total), prefix)
        check(abs(int(part) / int(total) - float(fraction)) < 1e-6, prefix)
        check(float(fraction) > 0.5 if changed else float(fraction) < 0.05, prefix)
    print("PASS two MJPEG frames, scene change and Linux reference")


if __name__ == "__main__":
    camera()
