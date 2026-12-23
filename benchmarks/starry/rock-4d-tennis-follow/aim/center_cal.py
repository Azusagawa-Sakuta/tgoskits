"""Estimate the car's forward line from stationary, centered ball detections.

Reads logs only. No camera or motor interface. The camera mount must stay fixed.
"""
import argparse
import json
from pathlib import Path
from statistics import median


def sample(path):
    rows = [json.loads(s) for s in path.read_text(encoding="utf8").splitlines() if s.startswith("{")]
    frames = [f for f in rows if f.get("kind") == "sent" and f.get("src") == "camera"]
    selected = []
    for f in frames:
        x, y, u, v = f["box"]
        if f["score"] >= .60 and .005 < x < u < .995 and .005 < y < v < .995:
            selected.append(((x+u)/2, (y+v)/2, u-x, v-y))
    if len(selected) < max(15, .60*len(frames)):
        raise ValueError(f"{path.name}: only {len(selected)}/{len(frames)} good, unclipped frames")
    center, vertical, width, height = map(median, zip(*selected))
    errors = sorted(abs(s[0]-center) for s in selected)
    scatter = errors[int(.90*len(errors))]
    if scatter > .012 or not (.30 < center < .70 and .025 < width < .45):
        raise ValueError(f"{path.name}: check ball placement and camera mount")
    return dict(log=path.name, frames=len(frames), good=len(selected), cx=center, cy=vertical,
                width=width, height=height, x_deviation90=scatter)


def measure(far, middle, near):
    one, mid, two = sample(far), sample(middle), sample(near)
    print(json.dumps([one, mid, two], indent=2))
    if two["width"] < one["width"] * 1.35 or two["width"] - one["width"] < .035:
        raise ValueError("insufficient change in apparent size")
    if not one["width"] + .01 <= mid["width"] <= two["width"] - .01:
        raise ValueError("intermediate ball size must lie between the far and near sizes")
    print("forward reference (box width, horizontal center)")
    print(tuple((round(d["width"], 5), round(d["cx"], 5)) for d in (one, mid, two)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("far", type=Path)
    parser.add_argument("middle", type=Path)
    parser.add_argument("near", type=Path)
    args = parser.parse_args()
    measure(args.far, args.middle, args.near)
