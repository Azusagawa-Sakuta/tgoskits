import json
from pathlib import Path

base = Path(r"validation\shm-10proc-soak-30m\shm-10proc-soak-30m\round-0001")

def load(name):
    out = []
    for line in (base / name).read_text().splitlines():
        if not line.startswith("RB "):
            continue
        try:
            row = json.loads(line[3:])
        except ValueError:
            continue
        out.append(row)
    return out

for name in ("w1-g0.log", "w4-g0.log"):
    rows = load(name)
    print(name, "events", len(rows), "first ticks:", [r for r in rows if r.get("event") == "tick"][:5])
    print("last ticks:", [r for r in rows if r.get("event") == "tick"][-3:])
    print("end:", [r for r in rows if r.get("event") == "end"])

imu = [r for r in load("w1-g0.log") if r.get("event") == "tick"]
est = [r for r in load("w4-g0.log") if r.get("event") == "tick"]
i = 0
prev = None
changes = []
for e in est:
    while i + 1 < len(imu) and imu[i + 1]["ns"] <= e["ns"]:
        i += 1
    sent = imu[i]["counts"][0][0]
    recv = e["counts"][0][0]
    diff = sent - recv
    if prev is None or diff != prev:
        changes.append((e["ns"], round(e["ns"] / 1e9, 3), sent, recv, diff))
        prev = diff
print("diff transitions", len(changes))
for x in changes[:30]:
    print(x)
print("tail changes:")
for x in changes[-10:]:
    print(x)
