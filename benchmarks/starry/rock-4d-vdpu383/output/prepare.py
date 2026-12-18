"""Generate the two issue #48 streams and exact per-frame NV12 references."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess


def sha256(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def generate(source, dest):
    dest.mkdir(exist_ok=True, parents=True)
    with source.open("rb") as f:
        header = f.readline(1024).split()
        if not {b"YUV4MPEG2", b"W1920", b"H1080", b"F50:1"}.issubset(header):
            raise ValueError("expected Crowd Run 1080p50 Y4M")
    provenance = {"source_sha256": sha256(source)}
    for tool in ("ffmpeg", "ffprobe"):
        provenance[tool] = subprocess.check_output([tool, "-version"], text=True).splitlines()[0]
    common = "force-cfr=1:aud=1:repeat-headers=1:scenecut=0:bframes=0:threads=3:slices=1:open-gop=0"
    variants = {
        "ip": ["-profile:v", "high", "-crf", "22", "-x264-params",
               common + ":keyint=24:min-keyint=24:cabac=1:ref=3"],
        "idr": ["-profile:v", "baseline", "-qp", "26", "-x264-params",
                common + ":keyint=1:min-keyint=1:cabac=0:no-deblock=1:psy=0"],
    }
    ffmpeg = ["ffmpeg", "-nostdin", "-v", "error", "-y", "-i"]
    hashes = []
    for kind, params in variants.items():
        clip = dest / f"1080-{kind}.h264"
        ref = clip.with_suffix(".nv12")
        subprocess.run([*ffmpeg, source, "-vf", "fps=fps=25:round=near,scale=1920:1080:flags=lanczos",
                        "-r", "25", "-frames:v", "48", "-pix_fmt", "yuv420p", "-c:v", "libx264",
                        "-preset", "veryfast", *params, "-f", "h264", clip], check=True)
        probe = json.loads(subprocess.check_output([
            "ffprobe", "-v", "error", "-show_entries",
            "stream=profile,avg_frame_rate:frame=key_frame,width,height,pix_fmt,pict_type",
            "-of", "json", clip]))
        stream, = probe["streams"]
        frames = probe["frames"]
        profile = "High" if kind == "ip" else "Baseline"
        if (profile not in stream["profile"] or stream["avg_frame_rate"] != "25/1"
                or len(frames) != 48 or clip.read_bytes().count(b"\x00\x00\x00\x01\x09") != 48):
            raise ValueError(f"unexpected stream: {stream}")
        for i, frame in enumerate(frames):
            key = kind == "idr" or i % 24 == 0
            if (frame["key_frame"], frame["pict_type"], frame["width"], frame["height"],
                frame["pix_fmt"]) != (int(key), "I" if key else "P", 1920, 1080, "yuv420p"):
                raise ValueError(f"unexpected frame {i}: {frame}")
        subprocess.run([*ffmpeg, clip, "-fps_mode", "passthrough", "-pix_fmt", "nv12",
                        "-f", "rawvideo", ref], check=True)
        if ref.stat().st_size != 48 * 3110400:
            raise ValueError(f"incorrect NV12 reference size: {ref}")
        provenance[kind] = {**stream, "pictures": "".join(f["pict_type"] for f in frames)}
        for path in (clip, ref):
            hashes.append(f"{sha256(path)}  {path.name}\n")
    (dest / "inputs.json").write_text(json.dumps(provenance, indent=2) + "\n", encoding="utf-8", newline="\n")
    (dest / "inputs.sha256").write_text("".join(hashes), encoding="ascii", newline="\n")
    print("".join(hashes), end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("y4m", type=Path)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    generate(args.y4m, args.directory)
