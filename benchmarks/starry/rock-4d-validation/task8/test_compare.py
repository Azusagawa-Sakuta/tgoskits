"""Synthetic records exercise the offline checker without accessing an NPU."""
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
import tempfile
import unittest

import verify


class ReadbackTest(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.root = Path(home.name)
        for phase, idle, start in (("fixed", verify.HIGH, 10), ("dynamic", verify.LOW, 90)):
            self.trace(phase + "a", start, 3588000, 60)
            self.trace(phase + "b", start + 1, 2002, 60)
            self.point(phase + "-before", start - 3, idle)
            for i in range(1, 4):
                self.point(f"{phase}-{i}", start + i * 10, verify.HIGH)
            self.point(phase + "-after", start + 62, idle)
        self.point("invalid", 153, verify.LOW, "invalid", -22)
        self.save("guard.log", "guard volt ret=-95 readback=700000000,775000\n"
                  "guard uid=65534 freq ret=-1 readback=700000000,775000\n")
        self.trace("recovery", 160, 3588000, 30)
        self.point("recovery-after", 191, verify.LOW)
        self.save("complete", "completed fixed and dynamic workloads\n")

    def save(self, name, data):
        (self.root / name).write_text(data, encoding="utf-8")

    def point(self, tag, sec, value, op="get", ret=0):
        self.save(tag + ".opp", f"OPP t={sec}.000000000 op={op} before={value} "
                  f"ret={ret} after={value}\n")

    def trace(self, tag, start, size, n):
        records = []
        for k in range(-2, n):
            t = (start + k) * 10**9
            records.append(f"R {k} {t} {t + 1} {t + 2} {t + 999999999} {size} 1 1 1")
        records.extend([f"MEM {(start + n) * 10**9} 1024 8192", f"END 0 0 {n}"])
        self.save(tag + ".log", "\n".join(records) + "\n")

    def check(self):
        with redirect_stdout(StringIO()):
            verify.compare(self.root)

    def test_valid_capture(self):
        self.check()

    def test_corruption_is_rejected(self):
        cases = [
            ("dynamic-2.opp", "110.", "100."),  # duplicate
            ("fixed-1.opp", "20.", "10."),  # outside model B
            ("dynamic-after.opp", "152.", "150."),  # before model B finished
            ("dynamic-3.opp", "800000000,800000", "700000000,775000"),
            ("fixedb.log", "END 0 0 60", "END 1 0 60"),
            ("invalid.opp", "ret=-22", "ret=0"),
            ("guard.log", "freq ret=-1", "freq ret=0"),
            ("recovery.log", "3588000 1 1 1", "3588000 0 1 1"),
            ("recovery-after.opp", "191.", "155."),
        ]
        for name, old, new in cases:
            with self.subTest(name=name):
                saved = (self.root / name).read_text(encoding="utf-8")
                self.assertIn(old, saved)
                self.save(name, saved.replace(old, new))
                try:
                    with self.assertRaises(ValueError):
                        self.check()
                finally:
                    self.save(name, saved)


if __name__ == "__main__":
    unittest.main()
