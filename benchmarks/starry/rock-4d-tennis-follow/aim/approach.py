"""Replay one measured approach with the production Tracker. Does not import ROS."""
import csv
import json
from pathlib import Path
import sys
from policy import Tracker

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from preview import pick


def compare():
    tracker = Tracker(300, pick)
    frames = (HERE/"approach.jsonl").read_text(encoding="utf8").splitlines()
    rows = []
    for i, f in enumerate(map(json.loads, frames), 1):
        source_id = f.pop("id")
        left, right = f.pop("usb")
        op, reason, a, b = tracker.decide(dict(f, id=i), f["detect_ms"]+1)
        x, _, u, _ = f["box"]
        rows.append(dict(id=source_id, capture_ms=f["capture_ms"], detect_ms=f["detect_ms"],
                         cx=round((x+u)/2,5), old_left=left, old_right=right,
                         new_left=-a, new_right=-b, op=op, reason=reason))
    return rows


def verify(rows):
    old = next(r for r in rows if r["old_left"] > r["old_right"])
    new = next(r for r in rows if r["new_left"] > r["new_right"])
    print("First left correction: recorded",old["id"],"replay",new["id"],
          "earlier by",old["capture_ms"]-new["capture_ms"],"ms")
    assert .45 <= new["cx"] < .50 and new["capture_ms"] < old["capture_ms"], "late correction"
    active = [r for r in rows if r["op"] in ("update", "start")]
    assert all(-24 <= r["new_right"] <= r["new_left"] <= -12 for r in active)
    assert all(r["new_left"]-r["new_right"] <= 10 for r in active)
    assert [r["op"] for r in rows] == ["confirm"]*2+["start"]+["update"]*(len(rows)-4)+["stop"]
    assert rows[-1]["reason"] == "near" and rows[-1]["new_left"] == rows[-1]["new_right"] == 0
    print("PASS earlier correction with continuous forward drive and unchanged near stop")


if __name__ == "__main__":
    data = compare()
    verify(data)
    if len(sys.argv) == 2:
        with Path(sys.argv[1]).open("w", encoding="utf-8-sig", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=data[0].keys())
            writer.writeheader()
            writer.writerows(data)
