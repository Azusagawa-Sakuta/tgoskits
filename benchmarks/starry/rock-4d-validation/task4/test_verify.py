"""Run the Task 4 verifier against isolated copies of the archived results."""

from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent
RECEIPTS = (ROOT / "receipts.txt").read_text(encoding="utf-8")


class StickyEvidenceTest(unittest.TestCase):
    def verify(self, text):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copyfile(ROOT / "verify.py", Path(tmp) / "verify.py")
            (Path(tmp) / "receipts.txt").write_text(text, encoding="utf-8")
            return subprocess.run(
                [sys.executable, "-B", "verify.py"], cwd=tmp,
                capture_output=True, text=True, timeout=10,
            )

    def reject(self, old, new):
        self.assertEqual(RECEIPTS.count(old), 1)
        result = self.verify(RECEIPTS.replace(old, new))
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertNotIn("PASS task 4", result.stdout)
        self.assertIn("final-probes", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_published_receipts(self):
        result = self.verify(RECEIPTS)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("PASS task 4", result.stdout)

    def test_missing_cross_user_evidence(self):
        for message in (
            "sticky directory protects a file owned by another user",
            "sticky unlink leaves the victim unchanged",
            "sticky directory protects rename of another user's file",
            "sticky rename leaves the source unchanged",
            "sticky directory protects another user's directory",
            "sticky rename protects an existing target owned by another user",
            "failed sticky replacement leaves both entries unchanged",
        ):
            with self.subTest(missing=message):
                self.reject(f"PASS: {message}\n", "")

    def test_ambiguous_probe_results(self):
        owner = "file owner can unlink its own sticky entry"
        line = f"PASS: {owner}\n"
        for replacement in (
            f"FAIL: {owner} (errno=1)\n",
            f"PASS: {owner} (incomplete)\n",
            line + line,
            line + f"FAIL: {owner} (errno=1)\n",
        ):
            with self.subTest(replacement=replacement):
                self.reject(line, replacement)

    def test_duplicate_probe_section(self):
        # A later successful section must not hide an earlier failure.
        self.reject("final-probes\n", "final-probes\nFAIL: unlink\n\nfinal-probes\n")


if __name__ == "__main__":
    unittest.main()
