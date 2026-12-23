"""Synthetic logs exercise the parser only. They are never used as board evidence."""
import contextlib
import hashlib
import io
from pathlib import Path
import tempfile
import unittest

from report import CASES, compare, load, measure, parse


def fixture(mode="baseline", kind="ip", core="0", cost=6, start=0):
    data = [f"run {mode} {kind} {core} 1920 1080 3110400"]
    c = 1 if core == "default" else int(core)
    for s in range(3):
        n = start + s * 240
        data.append(f"before {s} {n} {n} {n} 0 0 true false 0 10")
        for r in range(5):
            t = cost if r else 100
            data.append(f"round {s} {r} {t * 48 * 1000000}")
            for i in range(48):
                data.append(f"frame {r * 48 + i} {c} {c} 2048 1088 1 2 3 4 {t * 1000000} 5 6 1")
        n += 240
        data.extend(("pool 20 20", f"after {s} {n} {n} {n} 0 0 true false 0 10"))
    data.extend(f"micro {i} {c} {c} 100 200 10 20" for i in range(12))
    return "\n".join([*data, "done", ""])


def capture(folder, mode, cost, edit=None):
    folder.mkdir()
    states = []
    for i, (k, c) in enumerate(CASES):
        (folder / f"{k}-{c}.log").write_text(fixture(mode, k, c, cost, i * 720))
        for phase, n in (("before", i * 720), ("after", (i + 1) * 720)):
            states.append(f"stage={phase}-{k}-{c} policy=unchanged\n"
                          "cpu0.scaling_governor=unavailable\ncpu0.scaling_cur_freq=unavailable\n"
                          "cpu4.scaling_governor=performance\ncpu4.scaling_cur_freq=2016000\n"
                          "MemFree: 1024 kB\navailable: true\nfaulted: false\n"
                          f"submitted: {n}\ncompleted: {n}\nirq_handled: {n}\n"
                          "hw_errors: 0\ntimeouts: 0\nretained_dma: 0\n")
    state = "".join(states)
    if edit:
        state = state.replace(*edit, 1)
    (folder / "state.txt").write_text(state)
    (folder / "inputs.json").write_text("{}")
    (folder / "binary.sha256").write_text("a" * 64 + "  output\n")
    (folder / "inputs.sha256").write_text("".join(
        "b" * 64 + f"  1080-{k}.{e}\n" for k in ("ip", "idr") for e in ("h264", "nv12")))
    files = [hashlib.sha256(p.read_bytes()).hexdigest() + f"  {p.name}\n" for p in folder.iterdir()]
    (folder / "results.sha256").write_text("".join(files))


class TestReport(unittest.TestCase):
    def test_timing_boundaries(self):
        result = parse(fixture(), "baseline", "ip", "0")
        self.assertEqual(result["warnings"], [])
        summary = result["reports"][5]
        self.assertEqual(summary["round"], "measured")
        self.assertAlmostEqual(summary["copy"], 6.000012)
        self.assertAlmostEqual(summary["total"], 6.000021)
        self.assertEqual(summary["cpu"], 6)
        self.assertEqual(summary["p95"], summary["total"])
        self.assertAlmostEqual(summary["fps"], 1000 / summary["total"])
        data = [(0, 0, 0, 0, x * 1000000, 0, 0) for x in range(1, 21)]
        self.assertEqual(measure(data, 1)["p95"], 19)

    def test_invalid_or_incomplete_capture(self):
        for old, new in (("frame 0 ", "frame 1 "), ("frame 1 0 0", "frame 1 4 4"),
                         ("6000000 5 6 1", "6000000 5 6 0"), ("done", "done\nextra"),
                         ("pool 20", "pool 19"), ("true false 0", "true false 1"),
                         ("true false", "true true"), ("240 240 240", "240 239 240"),
                         ("240 240 240 0 0", "240 240 240 0 1"),
                         ("480 480 480 0 0 true false 0 10", "480 480 480 0 0 true false 0 11"),
                         ("2048 1088", "1920 1080"), ("round 2 4", "round 2 3")):
            with self.subTest(new=new), self.assertRaises(ValueError):
                parse(fixture().replace(old, new, 1), "baseline", "ip", "0")

    def test_irq_fallback_is_visible(self):
        result = parse(fixture().replace("720 720 720", "720 720 719"), "baseline", "ip", "0")
        self.assertIn("239/240", result["warnings"][0])

    def test_external_snapshots_match_sessions(self):
        with tempfile.TemporaryDirectory() as tmp:
            for i, edit in enumerate((("completed: 720", "completed: 721"),
                                      ("faulted: false", "faulted: true"),
                                      ("cpu4.scaling_cur_freq=2016000\n", ""))):
                path = Path(tmp) / str(i)
                capture(path, "baseline", 6, edit)
                with self.subTest(edit=edit), self.assertRaises(ValueError):
                    load(path, "baseline")

    def test_compare_rejects_regression_and_tampering(self):
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            a, b, c, dest = (Path(tmp) / d for d in ("a", "b", "c", "report"))
            capture(a, "baseline", 6)
            capture(b, "cached", 3)
            capture(c, "cached", 7)
            self.assertEqual(compare(a, b, dest), 0)
            self.assertIn("2016000", (dest / "comparison.md").read_text(encoding="utf-8"))
            self.assertEqual(compare(a, c, dest), 2)
            with (b / "ip-0.log").open("a") as f:
                f.write("changed")
            with self.assertRaises(ValueError):
                compare(a, b, dest)


if __name__ == "__main__":
    unittest.main()
