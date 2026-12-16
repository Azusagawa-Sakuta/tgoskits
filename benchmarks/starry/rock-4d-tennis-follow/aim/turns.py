"""Compare v5 USB commands to a new controller on identical, recorded boxes."""
import csv
import json
from itertools import groupby
from pathlib import Path
import sys

from policy import Tracker, forward_x


def compare_turns(pick):
    data = Path(__file__).with_name("turns.jsonl").read_text(encoding="utf8")
    rows = []
    for n, frames in groupby(map(json.loads, data.splitlines()), lambda r: r["segment"]):
        tracker = Tracker(300, pick)
        for i, frame in enumerate(frames, 1):
            op, why, left, right = tracker.decide(dict(frame, src="camera", id=i), frame["detect_ms"]+1)
            old = frame["usb"]
            x, _, u, _ = frame["box"]
            rows.append(dict(segment=n, id=frame["id"], capture_ms=frame["capture_ms"],
                             center=round((x+u)/2, 5), reference=round(forward_x(u-x), 5),
                             old_left=old[0] if old else None, old_right=old[1] if old else None,
                             new_left=-left, new_right=-right, op=op, why=why))
    return rows


def verify_turns(rows):
    assert [r["segment"] for r in rows if r["op"] == "start"] == [1, 4, 11]
    for n, segment in groupby(rows, lambda r: r["segment"]):
        group = list(segment)
        active = [r for r in group if r["op"] in ("start", "update")]
        assert len(active) == {1: 21, 4: 12, 11: 13}[n]
        assert group[-1]["op"] == "stop"
        assert group[-1]["why"] == ("near" if n == 1 else "lost")
        assert group[-1]["new_left"] == group[-1]["new_right"] == 0
        assert all(-22 <= min(r["new_left"], r["new_right"]) and
                   max(r["new_left"], r["new_right"]) <= -12 for r in active[1:])
        if n == 1:
            assert all((r["old_left"], r["old_right"]) == (r["new_left"], r["new_right"])
                       for r in active), "changed the successful approach"
            print("PASS approach 1, all 21 commands unchanged")
            continue
        sign = 1 if n == 11 else -1
        old, new = ([sign*(r[p+"_left"]-r[p+"_right"]) for r in active] for p in ("old", "new"))
        print("segment", n, "recorded", old, "replay", new)
        assert max(old) == 4 and old.count(4) == {4: 8, 11: 9}[n]
        assert new[:5] == [0, 3, 6, 9, 10], "insufficient steering near frame edge"
        assert all(0 < d <= 10 for d in new[1:])
        assert group[-2]["op"] == "hold" and group[-2]["old_left"] is None
    print("PASS both edge approaches, new command limits and original stop frames")


if __name__ == "__main__":
    import approach
    pick = approach.pick if hasattr(approach, "pick") else approach.detector_rule()
    rows = compare_turns(pick)
    if len(sys.argv) == 2:
        with Path(sys.argv[1]).open("w", encoding="utf-8-sig", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
    verify_turns(rows)
