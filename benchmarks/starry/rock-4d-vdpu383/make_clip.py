"""Generate deterministic, progressive H.264 Annex B fixtures for both decoders."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess

CASES = {f"{w}x{h}-{mode}": (w, h, mode)
         for w, h in [(320, 192), (1280, 720), (1920, 1080)] for mode in ("idr", "ip")}


def probe(directory):
    width, height, mode = CASES[directory.name]
    params = (directory / "params").read_text().split()
    w, h, warmup, measured = map(int, params)
    if (w, h) != (width, height) or min(warmup, measured) < 2:
        raise ValueError("invalid dimensions or phase length")
    path = directory / "clip.h264"
    data = path.read_bytes()
    # An I picture alone does not prove that the stream contains an IDR.
    types = [n[0] & 31 for n in re.split(rb"\x00\x00\x00?\x01", data) if n]
    slices = [kind for kind in types if 1 <= kind <= 5]
    count = warmup + measured
    info = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_entries",
        "stream=profile:frame=width,height,pix_fmt,pict_type,key_frame",
        "-of", "json", str(path)]))
    if (info["streams"][0]["profile"] not in ("Constrained Baseline", "Baseline")
            or len(info["frames"]) != count or types.count(9) != count or len(slices) != count):
        raise ValueError("expected one Baseline picture, AUD and slice per access unit")
    for i, frame in enumerate(info["frames"]):
        key = mode == "idr" or i in (0, warmup)
        if ((frame["width"], frame["height"], frame["pix_fmt"]) != (w, h, "yuv420p")
                or frame["key_frame"] != int(key) or frame["pict_type"] != ("I" if key else "P")
                or slices[i] != (5 if key else 1)):
            raise ValueError(f"unexpected input picture at frame {i}")
    return w, h, warmup, measured, hashlib.sha256(data).hexdigest()


def generate(directory, warmup, measured):
    w, h, mode = CASES[directory.name]
    count = warmup + measured
    directory.mkdir(parents=True, exist_ok=False)
    # Restart the GOP at the measurement boundary without recreating either decoder.
    subprocess.run([
        "ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", f"testsrc2=size={w}x{h}:rate=24",
        "-frames:v", str(count), "-c:v", "libx264", "-profile:v", "baseline",
        "-preset", "veryfast", "-tune", "zerolatency", "-threads:v", "1", "-refs", "1",
        "-bf", "0", "-g", "1" if mode == "idr" else str(count), "-qp", "26",
        "-force_key_frames", f"expr:eq(n,{warmup})", "-x264-params",
        "aud=1:repeat-headers=1:scenecut=0:slices=1:asm=0:cpu-independent=1",
        "-f", "h264", str(directory / "clip.h264")], check=True)
    (directory / "params").write_text(f"{w} {h} {warmup} {measured}\n")
    digest = probe(directory)[-1]
    print(f"{directory.name} warmup={warmup} measured={measured} sha256={digest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--case", choices=CASES, help="generate just one fixture")
    parser.add_argument("--warmup", type=int, default=4)
    parser.add_argument("--frames", type=int, default=24, help="measured frames")
    args = parser.parse_args()
    if min(args.warmup, args.frames) < 2:
        parser.error("each phase needs at least two pictures for I/P")
    for case in [args.case] if args.case else CASES:
        generate(args.root / case, args.warmup, args.frames)
