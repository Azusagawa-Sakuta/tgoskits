"""Offline tests with explicit fixtures. These never open a serial port."""
import contextlib
import hashlib
import io
from pathlib import Path
import unittest

from compare import compare, read_log
from inspect_pixels import CHUNK, COUNT, SIZE, WIDTH, HEIGHT, differences, frames


class LogChecks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Deliberately synthetic bytes and timing. Not a hardware observation.
        cls.clip = b"unit-test input"
        cls.raw = b"".join(bytes([i]) * SIZE for i in range(COUNT))
        digest = hashlib.sha256(cls.clip).hexdigest()
        cls.sw = ("SW_DONE frames=12 format=NV12 width=320 height=192 "
                  "elapsed_ns=100 process_ns=95 rusage_ns=100\n"
                  f"{digest}  clip.h264\n{hashlib.sha256(cls.raw).hexdigest()}  sw.nv12\n")
        cls.hw = "VDPU383_WARMUP luma_ok=1\n" + f"VDPU383_INPUT sha256={digest}\n"
        for i in range(COUNT):
            sha = hashlib.sha256(cls.raw[i*SIZE:(i+1)*SIZE]).hexdigest()
            cls.sw += f"SW_HASH {i} {sha}  -\n"
            cls.hw += f"VDPU383_CPU index={i} task_ns=7\n"
            cls.hw += (f"VDPU383_FRAME index={i} width=320 height=192 bytes={SIZE} "
                       f"irq=0x1 ns=10 sha256={sha}\n")
        cls.hw += "VDPU383_DONE frames=12 format=NV12 busy_ns=120\n"

    def run_compare(self, raw, hw):
        with contextlib.redirect_stdout(io.StringIO()) as report:
            compare(self.clip, raw, self.sw, hw)
        return report.getvalue()

    def test_fixture_and_reference(self):
        report = self.run_compare(self.raw, self.hw)
        self.assertIn("HW synchronous_poll_ns=120 task_cpu_ns=84 busy_percent=70.00", report)
        self.run_compare(None, self.hw)

    def test_fail_closed(self):
        for change in [("VDPU383_WARMUP", "missing"), ("luma_ok=1", "luma_ok=0"),
                       ("irq=0x1", "irq=0x3"), ("bytes=92160", "bytes=0"),
                       ("FRAME index=1 ", "FRAME index=2 "),
                       ("CPU index=1 ", "CPU index=2 "),
                       ("task_ns=7", "task_ns=11"), ("task_ns=7", "task_ns=0"),
                       ("task_ns=7", "unavailable"), ("busy_ns=120", "busy_ns=0"),
                       ("VDPU383_INPUT", "missing"), ("VDPU383_DONE", "missing")]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.run_compare(self.raw, self.hw.replace(*change, 1))
        missing = "\n".join(line for line in self.hw.splitlines() if "VDPU383_CPU" not in line)
        for hw in (missing, self.hw * 2, self.hw + "VDPU383_WARMUP luma_ok=1", self.hw + "VDPU383_FAIL",
                   self.hw + "ARCEOS_PANIC_EMERGENCY"):
            with self.assertRaises(ValueError):
                self.run_compare(self.raw, hw)
        with self.assertRaises(ValueError):
            self.run_compare(self.raw[::-1], self.hw)

    def test_published_mismatch_is_not_a_pass(self):
        root = Path(__file__).resolve().parent
        data = (root / "../../../drivers/ax-driver/src/vdpu383/clip.h264").read_bytes()
        sw = read_log(root / "results/software.txt")
        hw = read_log(root / "results/hardware.txt")
        with contextlib.redirect_stdout(io.StringIO()), self.assertRaisesRegex(
                ValueError, "pixel mismatch on frames "):
            compare(data, None, sw, hw)

    def test_indexed_capture(self):
        parts = [self.hw]
        for n in range(COUNT):
            for off in range(0, SIZE, CHUNK):
                block = self.raw[n*SIZE + off:n*SIZE + off + CHUNK]
                parts.append(f"VDPU383_BYTES index={n} offset={off} data={block.hex()}\n")
        text = "".join(parts)
        self.assertEqual(self.raw, b"".join(frames(text)))
        for broken in (text.replace("offset=128 ", "offset=0 ", 1),
                       text.replace("data=00", "data=01", 1), "".join(parts[:-1])):
            with self.assertRaises(ValueError):
                list(frames(broken))

    def test_component_coordinates(self):
        expected = bytes(SIZE)
        observed = bytearray(expected)
        observed[WIDTH+5] = 11
        observed[WIDTH*HEIGHT+WIDTH+7] = 42
        self.assertEqual(list(differences(observed, expected)), [
            ("Y", 1, 11, (5, 1, 11, 0)), ("U", 0, 0, None),
            ("V", 1, 42, (3, 1, 42, 0))])


if __name__ == "__main__":
    unittest.main()
