"""Generate a local HTML command timeline. A selected recording stays in the browser."""
import argparse
import csv
import json
from pathlib import Path
import re

from review import ROOT, records
from policy import forward_x


def build(root, tag):
    def read(kind):
        return (root / (tag + "-" + kind)).read_text(encoding="utf-8-sig")

    frames = [e for e in records(read("vision.log")) if e["kind"] == "sent"]
    first = frames[0]["capture_ms"]
    segments = list(csv.DictReader(read("segments.csv").splitlines()))
    commands = list(csv.DictReader(read("commands.csv").splitlines()))
    feedback = list(csv.DictReader(read("feedback.csv").splitlines()))
    meta = next(e for e in records(read("control.log")) if e["kind"] == "controller_ready")
    # Only draw a calibrated line for known real runs. Old runs used a fixed center.
    def reference(f):
        if meta.get("policy") == "v6" or tag == "ground14b":
            return round(forward_x(f["box"][2]-f["box"][0]), 4)
        if tag == "ground14a":
            return .5
        return None

    trace = [[f["capture_ms"]-first, f["detect_ms"]-first, f["id"],
              round(f["score"],6), round((f["box"][0]+f["box"][2])/2,4), reference(f)] for f in frames]
    events = [[int(c["tx_ms"])-first, int(c["ack_ms"])-first, int(c["id"]),
               int(c["left"]), int(c["right"]), float(c["v_m_s"]), float(c["w_rad_s"])]
              for c in commands if c["tx_ms"]]
    assert events and segments
    rows = [[int(s["n"]), float(s["start_s"]), float(s["stop_s"]),
             int(s["last_speed_to_stop_ms"]), s["reason"], int(s["peak_diff"])] for s in segments]
    raw = [[int(r["encoder_ms"])-first, int(r["state"]), int(r["enc0"]), int(r["enc1"])]
           for r in feedback]
    payload = json.dumps([tag, trace, events, rows, raw], separators=(",",":"))
    html = Path(__file__).with_name("timeline.html.in").read_text(encoding="utf8")
    (root / (tag+"-timeline.html")).write_bytes(
        html.replace("__DATA__",payload.replace("<",r"\u003c")).encode("utf8"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("tag")
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    if not re.fullmatch("[a-z][a-z0-9]{1,18}", args.tag):
        parser.error("invalid tag")
    build(args.root, args.tag)
