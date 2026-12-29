"""Pure box validation and logging shared by both nodes."""
import json
import math
import time

def now():
    return time.monotonic_ns() // 1000000

def log(kind, **record):
    print(json.dumps(dict(kind=kind, ms=now(), **record), separators=(",", ":")), flush=True)

def pick(box, score):
    if len(box) != 4 or not all(math.isfinite(a) and 0 <= a <= 1 for a in [score] + box):
        return "invalid", 0., 0.
    if score < .55:
        return "lost", 0., 0.
    x0, y0, x1, y1 = box
    if x0 >= x1 or y0 >= y1:
        return "invalid", 0., 0.
    if max(x1 - x0, y1 - y0) >= .36:
        return "near", 0., 0.
    error = (x0 + x1) / 2 - .5
    if abs(error) <= .095:
        return "center", .06, 0.
    return ("left" if error < 0 else "right"), 0., round(max(-.35,min(.35,-.9*error)),4)
