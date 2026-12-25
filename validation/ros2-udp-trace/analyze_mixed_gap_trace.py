import json
import re
from collections import defaultdict
from pathlib import Path

root = Path(r"validation\ros2-udp-mixed-gap-trace\mixed-udp-gap-trace-4m")
round_dir = root / "round-0001"
proc = json.loads((round_dir / "processes.json").read_text())
start = proc["windows"][0]["start_ns"] / 1e9
print("window start", start, "duration", (proc["windows"][0]["end_ns"] - proc["windows"][0]["start_ns"]) / 1e9)

gaps = []
for line in (round_dir / "w0-g0.log").read_text().splitlines():
    m = re.search(r"RB_TAKE_GAP ns=(\d+) sub=(\S+) seq=(\d+) last_seq=(\d+) missing=(\d+)", line)
    if m:
        gaps.append((int(m.group(1)) / 1e9 - start, int(m.group(3)), int(m.group(4)), int(m.group(5))))
print("gap events", len(gaps), "missing total", sum(g[3] for g in gaps))
print("rel range", round(gaps[0][0], 2), round(gaps[-1][0], 2))
for g in gaps[:20]:
    print("gap", round(g[0], 2), "seq", g[1], "last", g[2], "missing", g[3])
print("... last 10")
for g in gaps[-10:]:
    print("gap", round(g[0], 2), "seq", g[1], "last", g[2], "missing", g[3])

buckets = defaultdict(int)
for t, _, _, n in gaps:
    buckets[int(t // 5) * 5] += n
print("missing by 5s:")
for b in sorted(buckets):
    print(b, buckets[b])

def ticks(slot):
    out = []
    for line in (round_dir / f"w{slot}-g0.log").read_text().splitlines():
        if line.startswith("RB "):
            row = json.loads(line[3:])
            if row.get("event") == "tick":
                out.append((row["ns"] / 1e9 - start, row["counts"]))
    return out

for slot in (0, 2):
    ts = ticks(slot)
    slow = []
    for i in range(len(ts) - 1):
        iv = (ts[i + 1][0] - ts[i][0]) * 1000
        if iv > 320:
            slow.append((round(ts[i][0], 1), round(iv, 0)))
    print("slot", slot, "ticks", len(ts), "slow>320 count", len(slow), "first", slow[:20])

rows = [json.loads(x) for x in (round_dir / "resources.jsonl").read_text().splitlines()]
print("resource keys", list(rows[0].keys()))
for r in rows:
    t = r["monotonic_ns"] / 1e9 - start
    if -1 <= t <= 45:
        print("res", round(t, 1), r.get("phase"), "rss", r.get("rss_kib"), "mem", r.get("mem_available_kib"),
              "cpu_ticks", r.get("cpu_ticks"), "threads", r.get("threads"), "fds", r.get("fds"))
