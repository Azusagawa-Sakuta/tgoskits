"""Use small, synthetic /proc snapshots to test the host acceptance rules."""

import unittest

from counters import check_snapshots, parse_snapshot
from make_clip import CASES
from replay import check_exits


def snapshot(n, health=True):
    return ("available: true\n" + ("faulted: false\n" if health else "")
            + f"submitted: {n}\ncompleted: {n}\nirq_handled: {n + 1}\n"
            + "hw_errors: 0\ntimeouts: 0\n" + ("retained_dma: 0\n" if health else ""))


class Snapshots(unittest.TestCase):
    def test_one_successful_exit_per_case_in_order(self):
        lines = [f"{name} exit 0" for name in CASES]
        check_exits("\n".join(lines))
        check_exits("\n".join(line + " deltas [28, 28, 28, 0, 0]" for line in lines))
        for bad in (lines[1:], lines + [lines[0]], [lines[0][:-1] + "1", *lines[1:]],
                    [*lines, lines[0][:-1] + "1"], sorted(lines)):
            with self.subTest(records=bad), self.assertRaisesRegex(ValueError, "board exit"):
                check_exits("\n".join(bad))

    def test_legacy_and_current(self):
        for health in (False, True):
            self.assertEqual(parse_snapshot(snapshot(28, health), "fixture"),
                             (health, (28, 28, 29, 0, 0)))
        unordered = "\n".join(reversed(snapshot(28).splitlines()))
        self.assertEqual(parse_snapshot(unordered, "fixture", True),
                         (True, (28, 28, 29, 0, 0)))
        with self.assertRaisesRegex(ValueError, "missing VDPU383 health fields"):
            parse_snapshot(snapshot(28, False), "fixture", True)

    def test_reject_unhealthy_or_incomplete(self):
        for old, new in [
            ("available: true", "available: false"),
            ("faulted: false", "faulted: true"),
            ("retained_dma: 0", "retained_dma: 1"),
            ("faulted: false\n", ""),
            ("retained_dma: 0\n", ""),
            ("retained_dma: 0", "unknown: 0"),
            ("completed: 28", "completed: 28\ncompleted: 28"),
            ("submitted: 28", "submitted: 28x"),
            ("timeouts: 0", "timeouts: -0"),
            ("hw_errors: 0", "hw_errors: -2"),
            ("irq_handled: 29", f"irq_handled: {2**63}"),
        ]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                parse_snapshot(snapshot(28).replace(old, new), "fixture")

    def test_group_and_run_boundaries(self):
        log = "COUNTERS warmup 4 4 4 0 0\nCOUNTERS measured 24 24 24 0 0\n"
        data = {"before": snapshot(10), "after": snapshot(66),
                "a/before": snapshot(10), "a/after": snapshot(38), "a/hw.log": log,
                "b/before": snapshot(38), "b/after": snapshot(66), "b/hw.log": log}
        health, totals = check_snapshots(data.__getitem__, ["a", "b"], True)
        self.assertTrue(health)
        self.assertEqual(totals["completed"], 56)
        for path, wrong in [
            ("before", snapshot(10, False)),
            ("a/after", snapshot(38, False)),
            ("b/before", snapshot(39)),
            ("b/after", snapshot(66).replace("faulted: false", "faulted: true")),
            ("after", snapshot(67)),
            ("a/hw.log", log.replace("24 24 24", "24 24 22")),
            ("a/hw.log", log.splitlines()[0]),
        ]:
            with self.subTest(path=path), self.assertRaises(ValueError):
                check_snapshots({**data, path: wrong}.__getitem__, ["a", "b"], True)
