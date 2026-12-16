"""Synthetic cases for the strict hardware evidence check."""
import contextlib
import io
from pathlib import Path
import tempfile
import unittest

from verify import hardware


class HardwareEvidence(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.jobs = {
            "samea": (1, 100, 120, 135), "sameb": (1, 135, 0, 150),
            "splita": (1, 100, 120, 135), "splitb": (2, 110, 115, 140),
            "busy": (1, 100, 120, 135),
        }
        self.expected = {name: (job[0], [(80, 170, 1)]) for name, job in self.jobs.items()}
        (self.root / "reclaim.csv").write_text(
            "state,refs_end_ns,freed_ns,later_requests,dma_bytes\n"
            "Operational,113,118,0,8388608\n", encoding="ascii")

    def check_capture(self):
        rows = ["tag,frame,mask,start_ns,end_ns,done_ns"]
        rows.extend(f"{tag},0,{mask},{start},{pending},{done}"
                    for tag, (mask, start, pending, done) in self.jobs.items())
        (self.root / "hardware.csv").write_text("\n".join(rows) + "\n", encoding="ascii")
        with contextlib.redirect_stdout(io.StringIO()) as output:
            hardware(self.root, self.expected, (90, 110, 115, 145, 160, 0))
        return output.getvalue()

    def test_delimits_upper_and_lower_bounds(self):
        output = self.check_capture()
        self.assertIn("sameb first_poll_complete=1/1", output)
        self.assertIn("split confirmed_inflight_overlap_ms=0.000005", output)
        self.assertIn("dispatch_to_completion_overlap_ms=0.000025", output)

    def test_same_core_needs_disjoint_upper_bounds(self):
        self.jobs["sameb"] = (1, 130, 0, 150)
        with self.assertRaisesRegex(ValueError, "same-core"):
            self.check_capture()

    def test_distinct_cores_need_overlapping_lower_bounds(self):
        for start, pending in [(110, 0), (120, 125)]:
            self.jobs["splitb"] = (2, start, pending, 140)
            with self.subTest(pending=pending), self.assertRaisesRegex(ValueError, "no confirmed"):
                self.check_capture()

    def test_last_close_requires_first_pending_observation(self):
        for pending, done in [(0, 135), (115, 135), (120, 146)]:
            self.jobs["busy"] = (1, 100, pending, done)
            with self.subTest(pending=pending), self.assertRaisesRegex(ValueError, "last close"):
                self.check_capture()

    def test_incomplete_record_is_not_first_poll_complete(self):
        del self.jobs["sameb"]
        with self.assertRaisesRegex(ValueError, "incomplete"):
            self.check_capture()

    def test_invalid_pending_or_completion_rejected(self):
        for start, pending, done in [(100, 100, 110), (100, 120, 110), (100, 0, 171), (100, 0, 0)]:
            self.jobs["samea"] = (1, start, pending, done)
            with self.subTest(pending=pending), self.assertRaisesRegex(ValueError, "invalid hardware"):
                self.check_capture()


if __name__ == "__main__":
    unittest.main()
