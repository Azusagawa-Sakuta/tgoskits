"""Recompute UVC scene statistics locally without publishing camera images."""
import argparse
import ctypes as ct
import hashlib
import re
from pathlib import Path

ARCHIVE = Path(__file__).with_name("verify.txt")
NAMES = ("first.jpg", "changed.jpg", "linux1.jpg")
PAIRS = ("board_before_vs_after", "board_after_vs_linux")
SIZE = (640, 480)
TJPF_RGB = 0
TJFLAG_STOPONWARNING = 8192


def require(condition, message):
    if not condition:
        raise ValueError(message)


def decode(data):
    import numpy as np

    require(data.startswith(b"\xff\xd8") and data.endswith(b"\xff\xd9"), "JPEG markers")
    # Use the same TurboJPEG API and warning policy as valid_mjpeg() in jpeg_check.h.
    tj = ct.CDLL("libturbojpeg.so.0")
    tj.tjInitDecompress.restype = ct.c_void_p
    source = [ct.c_void_p, ct.c_char_p, ct.c_ulong]
    tj.tjDecompressHeader3.argtypes = source + [ct.POINTER(ct.c_int)] * 4
    tj.tjDecompress2.argtypes = source + [ct.c_void_p] + [ct.c_int] * 5
    tj.tjDestroy.argtypes = [ct.c_void_p]
    decoder = tj.tjInitDecompress()
    require(decoder, "cannot initialize TurboJPEG")
    try:
        w, h, sub, cs = (ct.c_int() for _ in range(4))
        require(tj.tjDecompressHeader3(decoder, data, len(data), ct.byref(w), ct.byref(h),
                                       ct.byref(sub), ct.byref(cs)) == 0, "corrupt JPEG header")
        require((w.value, h.value) == SIZE, "format or size mismatch")
        rgb = np.empty((h.value, w.value, 3), dtype=np.uint8)
        require(tj.tjDecompress2(decoder, data, len(data), rgb.ctypes.data, w.value, 0,
                                 h.value, TJPF_RGB, TJFLAG_STOPONWARNING) == 0,
                "corrupt JPEG scan data")
        return rgb.astype(np.int16)
    finally:
        tj.tjDestroy(decoder)


def measure(paths):
    import numpy as np

    photos, rows = [], []
    for name, path in zip(NAMES, paths):
        data = Path(path).read_bytes()
        photos.append(decode(data))
        rows.append(f"{name} 640x480 {len(data)} bytes sha256={hashlib.sha256(data).hexdigest()}")
    for prefix, a, b in zip(PAIRS, photos, photos[1:]):
        sums = np.abs(a - b).sum(axis=2)
        changed = int((sums > 60).sum())
        require(changed > sums.size / 2 if prefix == PAIRS[0] else changed < sums.size / 20,
                f"{prefix}: unexpected scene or repeated frame")
        rows.append(f"{prefix} mean_abs={sums.mean()/3:.4f} pixels_mean_abs_gt20="
                    f"{changed}/{sums.size} fraction={changed/sums.size:.6f}")
    return rows


def verify(paths=None, archive=ARCHIVE):
    rows = archive.read_text(encoding="utf-8").splitlines()
    require(len(rows) == 6 and rows[-1] == "TASK11_ARTIFACTS_OK", "incomplete archive")
    digests = set()
    for name, row in zip(NAMES, rows):
        match = re.fullmatch(re.escape(name) + r" 640x480 ([1-9]\d*) bytes sha256=([0-9a-f]{64})", row)
        require(match and int(match[1]) > 4, name)
        digests.add(match[2])
    require(len(digests) == 3, "duplicate image digest")
    for prefix, row in zip(PAIRS, rows[3:]):
        match = re.fullmatch(prefix + r" mean_abs=(\d+\.\d{4}) pixels_mean_abs_gt20="
                             r"(\d+)/307200 fraction=(\d+\.\d{6})", row)
        require(match and 0 <= float(match[1]) <= 255, prefix)
        count = int(match[2])
        require(count <= 307200 and match[3] == f"{count/307200:.6f}", prefix)
        require(count > 153600 if prefix == PAIRS[0] else count < 15360, prefix)
    if paths is not None:
        require(len(paths) == 3, "three local files required")
        actual = measure(paths)
        for observed, expected in zip(actual, rows):
            require(observed == expected, f"archive mismatch: {observed}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--images", nargs=3, type=Path, metavar=("FIRST", "CHANGED", "LINUX"))
    args = parser.parse_args()
    try:
        verify(args.images)
    except (ValueError, OSError, ImportError) as exc:
        parser.error(str(exc))
    print("PASS original images, sizes, hashes and scene differences" if args.images
          else "PASS archive structure only (supply --images to verify pixels)")
