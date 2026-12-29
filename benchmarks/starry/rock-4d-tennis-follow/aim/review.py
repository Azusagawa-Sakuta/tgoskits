"""Align vision, ROS and USB logs on the board's monotonic clock, offline.

Run with a single log prefix, e.g. python aim/review.py ground14a.
An acknowledged drive segment does not establish physical wheel movement.
"""
import argparse
import csv
import json
import math
import re
from collections import Counter
from pathlib import Path
from policy import forward_x

ROOT = Path(__file__).resolve().parent.parent
def commands(text):
    return re.findall(r"^ACK tx=(\d+) rx=(\d+) cmd=(\w+)(?: speed=(-?\d+),(-?\d+))?",text,re.M)
def observations(text):
    return [tuple(map(int,x)) for x in re.findall(
        r"OBS t=(\d+) e=(\d+) dt=(-?\d+) state=(\d+) rpm=(-?\d+),(-?\d+) enc=(-?\d+),(-?\d+)",text)]


def records(text):
    return [json.loads(line) for line in text.splitlines() if line.startswith("{")]


def write_rows(path, rows):
    if not rows:
        return
    with path.open("w", newline="", encoding="utf-8-sig") as out:
        w = csv.DictWriter(out, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)


def review(root, tag):
    def read(part):
        return (root / (tag + "-" + part + ".log")).read_text(encoding="utf8")

    vision = records(read("vision"))
    text = read("control")
    events = records(text)

    def group(kind):
        return [e for e in events if e["kind"] == kind]

    frames = {r["id"]: r for r in vision if r["kind"] == "sent"}
    first = group("window")[0]["first"]
    ready = group("controller_ready")[0]
    real = ready["mode"] == "enabled"
    extended = ready.get("policy") == "v6"
    calibrated = extended or tag == "ground14b"
    ack = [a for a in commands(text) if a[2] in ("11", "13")]
    obs = observations(text)
    cmds = group("command")
    last = group("finish")
    faults = []
    if len(frames) != sum(r["kind"] == "sent" for r in vision):
        faults.append("duplicate frame ID")
    if len(last) != 1 or last[0]["reason"] != "time_limit":
        faults.append("no normal timeout")
    if "Traceback" in text or "ABORT" in text or "FAIL " in text:
        faults.append("control error")
    if real and (not group("usb_final") or not obs or obs[-1][3] != 0):
        faults.append("missing USB final state 0")
    if not real and (ack or obs):
        faults.append("USB traffic during preview")
    ref = math.pi * .062 * 1.5 / 60
    timeline, segments, current = [], [], []
    pos = 0
    for e in cmds:
        event = e["event"]
        f = frames[e["id"]]
        a, b = -e["s0"], -e["s1"]
        if e["capture_ms"] != f["capture_ms"] or e["usb_enabled"] != real:
            faults.append("source mismatch at " + str(e["id"]))
        within_limits = (17 <= min(a,b) <= max(a,b) <= 22 and abs(a-b) <= 4)
        if extended and abs(a-b) > 4:
            within_limits = 12 <= min(a,b) and max(a,b) == 22 and abs(a-b) <= 10
        if (abs(e["v"] - (a+b)*ref/2) > 1e-7 or abs(e["w"] - (b-a)*ref/.16) > 1e-7
                or (event == "start" and (a, b) != (24, 24))
                or (event == "update" and not within_limits)
                or (event == "stop" and (a or b))):
            faults.append("velocity mismatch at " + str(e["id"]))
        if event != "stop" and (event == "start") == bool(current):
            faults.append("invalid command order")
        tx = rx = None
        # An idle timeout publishes zero Twist without sending a second brake.
        if real and (current or event != "stop"):
            expected = "11" if event == "stop" else "13"
            if pos >= len(ack) or ack[pos][2] != expected:
                faults.append("missing ACK at " + str(e["id"]))
                break
            item = ack[pos]
            pos += 1
            tx, rx = map(int, item[:2])
            if (expected == "13" and tuple(map(int, item[3:])) != (-a, -b)) or not (
                    f["detect_ms"] <= tx <= rx <= e["ms"] + 1):
                faults.append("USB mismatch at " + str(e["id"]))
        x, y, u, v = f["box"]
        error = (x+u)/2-forward_x(u-x) if calibrated and f["score"]>=.55 else None
        if extended and event == "update":
            if error is None or (a-b)*error < 0:
                faults.append("turn away from target at " + str(e["id"]))
            if abs(a-b) > 4 and (error is None or abs(error) < .164):
                faults.append("tight turn near center at " + str(e["id"]))
        row = dict(id=e["id"], camera_seq=f["seq"], capture_ms=f["capture_ms"],
                   detect_ms=f["detect_ms"], relative_s=round((f["capture_ms"]-first)/1000,3),
                   score=f["score"], center_x=round((x+u)/2,4), size=round(max(u-x,v-y),4),
                   event=event, reason=e["reason"], v_m_s=round(e["v"],6),
                   w_rad_s=round(e["w"],6), left=-a, right=-b, tx_ms=tx, ack_ms=rx,
                   twist_ms=e["ms"], diff=abs(a-b),
                   error_px=round(error*640,1) if error is not None else None)
        timeline.append(row)
        if event != "stop":
            current.append(row)
        elif current:
            clock = "tx_ms" if real else "twist_ms"
            st, end = current[0][clock], row[clock]
            direction = Counter("left" if p["w_rad_s"] > 0 else "right" if p["w_rad_s"] < 0
                                else "straight" for p in current)
            segments.append(dict(n=len(segments)+1, start_s=(st-first)/1000,
                stop_s=(end-first)/1000, duration_ms=end-st, first_id=current[0]["id"],
                stop_id=e["id"], speed_commands=len(current), straight=direction["straight"],
                left=direction["left"], right=direction["right"], reason=e["reason"],
                last_speed_to_stop_ms=end-current[-1][clock],
                last_speed_to_ack_ms=rx-current[-1][clock] if real else None,
                frame_to_stop_ms=end-f["capture_ms"], peak_diff=max(r["diff"] for r in current),
                tight_updates=sum(r["diff"]>4 for r in current),
                initial_error_px=current[0]["error_px"], last_error_px=current[-1]["error_px"]))
            current = []
    if current or pos != len(ack):
        faults.append("unmatched USB or motion commands")
    feedback = []
    for start, end, age, state, rpm0, rpm1, enc0, enc1 in obs:
        feedback.append(dict(status_ms=start, encoder_ms=end, relative_s=(end-first)/1000,
                             since_start_ms=age, state=state, rpm0=rpm0, rpm1=rpm1, enc0=enc0, enc1=enc1))
    if real:
        for seg in segments:
            # Link a sample only to the current segment. A new INIT resets counts.
            start = first+round(seg["start_s"]*1000)
            stop = first+round(seg["stop_s"]*1000)
            after = next((p for p in feedback if p["status_ms"] >= stop), None)
            if not after or after["state"] != 0 or after["status_ms"] - after["since_start_ms"] != start:
                faults.append("missing disarm observation for segment " + str(seg["n"]))
                continue
            seg.update(state0_ms=after["status_ms"], enc0=after["enc0"], enc1=after["enc1"])
    write_rows(root / (tag+"-commands.csv"), timeline)
    write_rows(root / (tag+"-segments.csv"), segments)
    write_rows(root / (tag+"-feedback.csv"), feedback)
    print("input", tag, "USB enabled", real, "first capture", first,
          "controller ms", last[0]["ms"]-first if last else "incomplete")
    print("sent", len(frames), "camera gaps", sum(e["kind"]=="camera_gap" for e in vision),
          "processed", len(group("frame")), "frames by reason", dict(Counter(e["why"] for e in group("frame"))))
    print("commands", dict(Counter(e["event"] for e in cmds)), "speed/stop ACKs", len(ack),
          "final state", obs[-1][3] if obs else None, "nonzero feedback", sum(any(z[4:]) for z in obs))
    print("completed command segments", len(segments), dict(Counter(s["reason"] for s in segments)))
    if segments:
        print("motion command time", sum(s["duration_ms"] for s in segments), "ms, last speed to stop",
              min(s["last_speed_to_stop_ms"] for s in segments), "to",
              max(s["last_speed_to_stop_ms"] for s in segments), "ms")
    if faults:
        raise ValueError((len(faults),faults[:6]))
    print("Consistent command log. Physical motion and stopping time require observation.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", type=lambda t: t if re.fullmatch("[a-z][a-z0-9]{1,18}", t) else parser.error("bad tag"))
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    review(args.root, args.tag)
