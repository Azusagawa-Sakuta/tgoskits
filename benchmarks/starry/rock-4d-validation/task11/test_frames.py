"""Host contract tests for the shared C decoder and the private-image verifier."""
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image
import verify


def jpeg(color, size=(640, 480)):
    data = io.BytesIO()
    Image.new("RGB", size, color).save(data, format="JPEG")
    return data.getvalue()


class FrameChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)

    def test_capture(self):
        exe = self.dir / "decode"
        src = r"""
#include <stdio.h>
#include "jpeg_check.h"
int main(void) {
    unsigned char buf[65536];
    size_t n = fread(buf, 1, sizeof buf, stdin);
    return valid_mjpeg(buf, n, 640, 480) ? 0 : 1;
}
"""
        subprocess.run([os.environ.get("CC", "cc"), "-I", str(verify.ARCHIVE.parent),
                        "-Wall", "-Wextra", "-Werror", "-x", "c", "-", "-lturbojpeg",
                        "-o", str(exe)], input=src.encode(), check=True)
        raw = jpeg("red")
        for case, data, expected in (
            ("valid", raw, 0), ("markers", b"\xff\xd8\xff\xd9", 1),
            ("corrupt", b"\xff\xd8invalid\xff\xd9", 1),
            ("truncated", raw[:-99], 1), ("false EOI", raw[:len(raw)//2]+raw[-2:], 1),
            ("size", jpeg("red", (320, 240)), 1),
        ):
            with self.subTest(case=case):
                self.assertEqual(subprocess.run([str(exe)], input=data).returncode, expected)

    def test_false_eoi_with_matching_archive(self):
        paths = [self.dir / n for n in verify.NAMES]
        raw = jpeg("black")
        paths[0].write_bytes(raw[:len(raw)//2] + raw[-2:])
        paths[1].write_bytes(jpeg("white"))
        paths[2].write_bytes(jpeg("ivory"))

        # Recreate the permissive decoder's archive, including its padded pixels.
        def permissive(data):
            with Image.open(io.BytesIO(data)) as photo:
                return np.asarray(photo.convert("RGB"), dtype=np.int16)

        with patch.object(verify, "decode", permissive):
            rows = verify.measure(paths)
        (self.dir / "verify.txt").write_text(
            "\n".join(rows + ["TASK11_ARTIFACTS_OK"]), encoding="utf-8")
        script = shutil.copy(verify.__file__, self.dir)
        result = subprocess.run([sys.executable, "-B", script, "--images", *paths],
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("corrupt JPEG scan data", result.stderr)

    def test_images_and_archive(self):
        paths = [self.dir / n for n in verify.NAMES]
        for path, color in zip(paths, ("black", "white", "ivory")):
            path.write_bytes(jpeg(color))
        record = self.dir / "stats.txt"
        stats = verify.measure(paths)
        for row in (None, 0, 3):
            lines = stats.copy()
            if row == 0:
                lines[0] = lines[0].split("sha256=")[0] + "sha256=" + "0" * 64
            if row == 3:
                lines[3] = lines[3].replace("255.0000", "250.0000")
            record.write_text("\n".join(lines + ["TASK11_ARTIFACTS_OK"]), encoding="utf-8")
            if row is None:
                verify.verify(paths, record)
            else:
                with self.assertRaisesRegex(ValueError, "archive mismatch"):
                    verify.verify(paths, record)
        paths[1].write_bytes(paths[0].read_bytes())
        with self.assertRaisesRegex(ValueError, "repeated frame"):
            verify.measure(paths)


if __name__ == "__main__":
    unittest.main()
