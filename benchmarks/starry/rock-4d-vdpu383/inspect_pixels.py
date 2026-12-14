"""Reassemble a vdpu383-capture serial log and locate the first NV12 differences."""
import argparse
import hashlib
from pathlib import Path
import re

from compare import read_log, require

WIDTH, HEIGHT, COUNT = 320, 192, 12
SIZE = WIDTH * HEIGHT * 3 // 2
CHUNK = 128


def frames(text):
    require(text.count("VDPU383_INPUT ") == 1, "expected one capture")
    require(text.count("VDPU383_DONE ") == 1 and "VDPU383_FAIL" not in text,
            "run did not finish cleanly")
    rows = re.findall(r"VDPU383_FRAME index=(\d+) width=320 height=192 bytes=92160 "
                      r"irq=(0x[0-9a-f]+) ns=\d+ sha256=([0-9a-f]{64})", text)
    require(len(rows) == text.count("VDPU383_FRAME ") == COUNT, "expected 12 frames")
    chunks = re.finditer(r"VDPU383_BYTES index=(\d+) offset=(\d+) data=([0-9a-f]+)", text)
    require(text.count("VDPU383_BYTES ") == COUNT * (SIZE // CHUNK),
            "missing or duplicate lines in UART capture")
    for i, (num, irq, digest) in enumerate(rows):
        require(int(num) == i and int(irq, 16) & 0x83ff == 1, f"frame status/order {i}")
        result = bytearray()
        for off in range(0, SIZE, CHUNK):
            row = next(chunks, None)
            require(row is not None and int(row[1]) == i and int(row[2]) == off
                    and len(row[3]) == 2 * CHUNK, f"bad chunk at frame {i} offset {off}")
            result.extend(bytes.fromhex(row[3]))
        require(hashlib.sha256(result).hexdigest() == digest, f"UART checksum frame {i}")
        yield bytes(result)


def differences(actual, reference):
    """Return counts and the first difference in each component's own grid."""
    y = WIDTH * HEIGHT
    for channel, start, stop, step, pitch in (
        ("Y", 0, y, 1, WIDTH), ("U", y, SIZE, 2, WIDTH // 2),
        ("V", y + 1, SIZE, 2, WIDTH // 2)
    ):
        wrong = max_delta = 0
        first = None
        for j, k in enumerate(range(start, stop, step)):
            if actual[k] != reference[k]:
                if first is None:
                    first = (j % pitch, j // pitch, actual[k], reference[k])
                wrong += 1
                max_delta = max(max_delta, abs(actual[k] - reference[k]))
        yield channel, wrong, max_delta, first


def inspect(raw, text):
    require(len(raw) == COUNT * SIZE, "incorrect NV12 reference length")
    bad = 0
    for i, hw in enumerate(frames(text)):
        sw = raw[SIZE*i:SIZE*(i+1)]
        if hw != sw:
            bad += 1
            for channel, wrong, delta, first in differences(hw, sw):
                print(f"frame={i} channel={channel} wrong={wrong} max_delta={delta}"
                      f" first_xy_hw_sw={first}")
            chroma = hw[WIDTH*HEIGHT:]
            swapped = bytearray(chroma)
            swapped[::2], swapped[1::2] = chroma[1::2], chroma[::2]
            if hw[:WIDTH*HEIGHT] + swapped == sw:
                print(f"frame={i} exact match only after swapping U and V")
    require(bad == 0, f"{bad} frames differ")
    print("All captured NV12 bytes match. Run compare.py for full acceptance.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("reference_nv12", type=Path)
    parser.add_argument("capture_log", type=Path)
    args = parser.parse_args()
    try:
        inspect(args.reference_nv12.read_bytes(), read_log(args.capture_log))
    except ValueError as exc:
        raise SystemExit(f"FAIL {exc}") from exc
