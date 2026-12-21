"""Compare ordered, packed NV12 frames with FFmpeg before publishing timings."""

import argparse
from contextlib import ExitStack
import hashlib
from pathlib import Path
import subprocess

from make_clip import CASES, probe


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read_log(path, kind, width, height, warmup, measured, digest):
    lines = iter(path.read_text().splitlines())

    def fields(label, count):
        row = next(lines, "").split()
        require(len(row) == count + 1 and row[0] == label, f"{path}: expected {label}")
        return row[1:]

    require(fields("INPUT", 1) == [digest], f"{path}: input SHA-256")
    if kind == "hw":
        paired = hashlib.sha256(path.with_name("sw.log").read_bytes()).hexdigest()
        require(fields("SW_LOG", 1) == [paired], f"{path}: software log SHA-256")
    results = {}
    index = 0
    for phase, count in [("warmup", warmup), ("measured", measured)]:
        decode, copy, durations = 0, 0, []
        for _ in range(count):
            i, w, h, dec, pack = map(int, fields("FRAME", 5))
            require((i, w, h) == (index, width, height) and min(dec, pack) > 0,
                    f"{path}: invalid order, dimensions or timing at frame {index}")
            decode += dec
            copy += pack
            durations.append(dec + pack)
            index += 1
        backend, name, frames, cpu, write = fields("PHASE", 5)
        require((backend, name, int(frames)) == (kind, phase, count)
                and min(int(cpu), int(write)) > 0, f"{path}: invalid phase or CPU/write time")
        total = decode + copy
        p95 = sorted(durations)[(95 * count - 1) // 100]
        summary = (f"{kind} {phase} frames={count} mean_ms={total/count/1e6:.3f} "
                   f"p95_ms={p95/1e6:.3f} fps={count*1e9/total:.2f} process_ms={int(cpu)/1e6:.3f} "
                   f"decode_ms={decode/1e6:.3f} copy_ms={copy/1e6:.3f} write_ms={int(write)/1e6:.3f}")
        if kind == "hw":
            name, *values = fields("COUNTERS", 6)
            submitted, completed, irq, errors, timeouts = map(int, values)
            require(name == phase and submitted == completed == count and 0 <= irq <= count
                    and errors == timeouts == 0, f"{path}: invalid VDPU383 counters ({phase})")
            summary += (f" submitted={submitted} completed={completed} irq_handled={irq}"
                        f" hw_errors={errors} timeouts={timeouts}")
        results[phase] = (total, summary)
    output, = fields("OUTPUT", 1)
    require(next(lines, None) is None, f"{path}: trailing records")
    return results, output


def compare_pixels(reference, streams, width, height, count):
    size = width * height * 3 // 2
    digests = {kind: hashlib.sha256() for kind in streams}
    for index in range(count):
        expected = reference.read(size)
        require(len(expected) == size, f"truncated reference frame {index}")
        for kind, stream in streams.items():
            actual = stream.read(size)
            require(len(actual) == size, f"{kind}: truncated frame {index}")
            if actual != expected:
                offset = next(i for i in range(size) if actual[i] != expected[i])
                plane = "Y" if offset < width * height else "UV"[offset % 2]
                raise ValueError(f"{kind}: frame {index}, {plane} mismatch at NV12 byte {offset}")
            digests[kind].update(actual)
    require(not reference.read(1), "extra reference frame")
    for kind, stream in streams.items():
        require(not stream.read(1), f"{kind}: trailing pixels")
    return {kind: digest.hexdigest() for kind, digest in digests.items()}


def compare(directory, software_only):
    w, h, warmup, measured, digest = probe(directory)
    kinds = ["sw"] if software_only else ["sw", "hw"]
    runs, hashes = {}, {}
    with ExitStack() as files:
        streams = {}
        for kind in kinds:
            runs[kind], hashes[kind] = read_log(directory / f"{kind}.log", kind,
                                                w, h, warmup, measured, digest)
            streams[kind] = files.enter_context((directory / f"{kind}.nv12").open("rb"))
        command = ["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-i", str(directory / "clip.h264"),
                   "-pix_fmt", "nv12", "-f", "rawvideo", "-"]
        with subprocess.Popen(command, stdout=subprocess.PIPE) as ffmpeg:
            try:
                actual = compare_pixels(ffmpeg.stdout, streams, w, h, warmup + measured)
                require(ffmpeg.wait() == 0, "reference decode failed")
            finally:
                if ffmpeg.poll() is None:
                    ffmpeg.kill()
        require(actual == hashes, f"{directory}: returned NV12 SHA-256")
    print(f"{directory.name} {'SW+FFmpeg' if software_only else 'SW+HW+FFmpeg'} "
          f"PASS NV12 equal={warmup + measured} input={digest} output={actual['sw']}")
    for phase in ("warmup", "measured"):
        for kind in kinds:
            print(runs[kind][phase][1])
    if not software_only:
        print(f"measured speedup={runs['sw']['measured'][0]/runs['hw']['measured'][0]:.3f}x")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--software-only", action="store_true")
    parser.add_argument("--complete", action="store_true",
                        help="require one result for every resolution and coding mode")
    parser.add_argument("cases", type=Path, nargs="+")
    args = parser.parse_args()
    if args.complete:
        names = [case.name for case in args.cases]
        if len(set(names)) != len(names):
            parser.error("duplicate case in complete matrix")
        if set(names) != set(CASES):
            parser.error(f"missing cases: {sorted(set(CASES) - set(names))}, "
                         f"unknown cases: {sorted(set(names) - set(CASES))}")
    for case in args.cases:
        try:
            compare(case, args.software_only)
        except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
            raise SystemExit(f"FAIL {case}: {exc}") from exc
    if args.complete:
        print(f"PASS {len(CASES)} cases ({'SW+FFmpeg' if args.software_only else 'SW+HW+FFmpeg'})")
