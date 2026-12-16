"""Audit the published observations offline. This script never talks to a board."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent
PROFILES = {"standard": (256, 1024), "small": (100, 512), "throughput": (156250, 1200)}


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
    print("PASS historical 1 Gbps full duplex, 256 UDP packets both ways")


def endpoint(line, side, profile):
    """Recompute the exit decision, discounting packets in the tail."""
    count, size = PROFILES[profile]
    match = re.fullmatch(
        rf"{side} rx=(\d+) tx=(\d+) missing=(\d+) dup=(\d+) bad=(\d+) profile={profile} size={size}"
        r"(?: seconds=30 late=(\d+) rx_mbps=(\d+\.\d{6}) loss_pct=(\d+\.\d{6}))?", line)
    check(match, line)
    rx, tx, missing, dup, bad = map(int, match.groups()[:5])
    check(tx <= count and rx + missing == count, line)
    ok = tx == count and dup == bad == 0
    if profile == "throughput":
        check(match[6] and int(match[6]) <= rx, line)
        rate = (rx - int(match[6])) * size * 8 / 30_000_000
        loss = 100 * missing / count
        check(match[7] == f"{rate:.6f}" and match[8] == f"{loss:.6f}", line)
        ok = ok and rate >= 49 and loss <= 1
    else:
        check(match[6] is None, line)
        ok = ok and missing == 0
    return rx, tx, int(not ok)


def verify_runs(content, expected=frozenset({1000, 100}), *, integrated=False):
    """Check each recorded attempt and identify the latest result for each profile."""
    header, *blocks = content.strip().split("\n\n")
    phase = "post-merge" if integrated else "pre-merge"
    check(phase in header, "missing provenance")
    speed = None
    latest = {}
    runs = set()
    for block in blocks:
        title, *lines = block.splitlines()
        if title.startswith("BOOT "):
            speed = int(title.split()[1])
            check(speed in (1000, 100) and speed not in latest, title)
            link = [s.split("dwmac4: link ")[1] for s in lines if "dwmac4: link " in s]
            up = f"up ({speed} Mbps, full)"
            reconnect = integrated and speed == 1000
            check(link == ([up, "down", up] if reconnect else [up]), title)
            if integrated:
                pc_link = "Up 1 Gbps" if speed == 1000 else "Up 100 Mbps"
                check(any(s.endswith(pc_link) for s in lines), f"PC link: {title}")
            latest[speed] = {}
            continue
        kind, tag, profile = title.split()
        check(speed and kind == "RUN" and title not in runs, title)
        runs.add(title)
        ready, board, status, pc, code = lines
        check(ready == "R4_UDP_READY", title)
        brx, btx, bcode = endpoint(board, "BOARD", profile)
        prx, ptx, pcode = endpoint(pc, "PC", profile)
        check(brx <= ptx and prx <= btx, title)
        check(status == f"END_UDP{bcode}" and code == f"PC_RETURN={pcode}", title)
        latest[speed][profile] = bcode == pcode == 0
        if bcode or pcode:
            print(f"Recorded failed attempt: {tag} {profile}, board={bcode} PC={pcode}")
    check(set(latest) == expected, "missing link speed or extra boot")
    for speed, outcomes in latest.items():
        required = {"standard", "small"} if integrated and speed == 1000 else PROFILES.keys()
        check(outcomes.keys() == required, f"incomplete {speed} Mbps series")
        result = "PASS" if all(outcomes.values()) else "FAIL"
        print(f"{result} {speed} Mbps full duplex, both directions, {outcomes}")
    return latest


if __name__ == "__main__":
    link_test()
    latest = verify_runs(read("preview.txt"))
    check(all(all(row.values()) for row in latest.values()), "latest test series failed")
    current = verify_runs(read("candidate.txt"), expected={100})
    check(all(current[100].values()), "updated GMAC candidate failed")
    merged = verify_runs(read("integrated.txt"), integrated=True)
    check(all(all(row.values()) for row in merged.values()), "integrated GMAC failed")
