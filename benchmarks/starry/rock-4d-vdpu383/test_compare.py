"""Exercise the host verifier with controlled corruptions, without board access."""

import hashlib
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from compare import compare_pixels, read_log


class Verification(unittest.TestCase):
    def test_phase_boundaries_and_hardware_evidence(self):
        # A slow warmup must not affect either the measured mean or its P95.
        sw = b"the software run paired with this hardware capture\n"
        log = f"""INPUT digest
SW_LOG {hashlib.sha256(sw).hexdigest()}
FRAME 0 2 2 9000000 1000000
FRAME 1 2 2 8000000 1000000
PHASE hw warmup 2 3000000 1000000
COUNTERS warmup 2 2 0 0 0
FRAME 2 2 2 1000000 1000000
FRAME 3 2 2 2000000 1000000
PHASE hw measured 2 1500000 500000
COUNTERS measured 2 2 2 0 0
OUTPUT pixels
"""
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "hw.log"
            software = path.with_name("sw.log")
            software.write_bytes(sw)

            def verify(text):
                path.write_text(text)
                return read_log(path, "hw", 2, 2, 2, 2, "digest")

            runs, _ = verify(log)
            self.assertEqual(runs["warmup"][0], 19000000)
            self.assertIn("mean_ms=2.500 p95_ms=3.000 fps=400.00 process_ms=1.500",
                          runs["measured"][1])
            for old, new in [
                ("INPUT digest", "INPUT other"),
                ("FRAME 2", "FRAME 3"),
                ("FRAME 3 2 2", "FRAME 3 4 2"),
                ("warmup", "measured"),
                ("1500000", "-1"),
                ("COUNTERS measured", "MISSING"),
                ("measured 2 2 2 0 0", "measured 2 1 1 0 0"),
                ("measured 2 2 2 0 0", "measured 2 2 2 1 0"),
                ("measured 2 2 2 0 0", "measured 2 2 2 0 1"),
            ]:
                with self.subTest(replacement=new), self.assertRaises(ValueError):
                    verify(log.replace(old, new))
            software.write_bytes(b"a different run of the same clip\n")
            with self.assertRaisesRegex(ValueError, "software log SHA-256"):
                verify(log)

    def test_ordered_nv12_including_chroma(self):
        pixels = b"abcdUVefghXY"

        def verify(hw):
            return compare_pixels(BytesIO(pixels), {"sw": BytesIO(pixels), "hw": BytesIO(hw)},
                                  2, 2, 2)

        hashes = verify(pixels)
        self.assertEqual(hashes["sw"], hashes["hw"])
        for data, reason in [(pixels[:6] * 2, "frame 1, Y"), (pixels[:-1] + b"Z", "frame 1, V"),
                             (pixels[:-1], "truncated frame 1"), (pixels * 2, "trailing pixels")]:
            with self.subTest(data=data), self.assertRaisesRegex(ValueError, reason):
                verify(data)
