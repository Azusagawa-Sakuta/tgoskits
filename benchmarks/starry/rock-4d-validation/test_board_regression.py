import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import board_regression as regression


class ManifestTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "trial"
        self.root.mkdir()
        (self.root / "fixeda.log").write_text("META fixeda A 1 61 soak\nEND 0 0 61\n", encoding="utf-8")
        (self.root / "console.txt").write_text("rknpu load ...\n", encoding="utf-8")
        self.image = Path(self.temp.name) / "image.bin"
        self.image.write_bytes(b"kernel image")

    def seal(self, **changes):
        options = dict(suite="task8", commit="a" * 40, image=self.image, console_logs=["console.txt"])
        options.update(changes)
        return regression.write_seal(self.root, self.root / "manifest.json", **options)

    def test_round_trip_seals_console_and_all_trial_files(self):
        manifest = self.seal()
        self.assertEqual(manifest["schema"], "rock4d-regression-v1")
        self.assertEqual(manifest["console_logs"], ["console.txt"])
        self.assertEqual(set(manifest["artifacts"]), {"fixeda.log", "console.txt"})
        self.assertEqual(regression.verify(self.root)["source"]["commit"], "a" * 40)

    def test_changed_or_missing_file_is_rejected(self):
        self.seal()
        (self.root / "fixeda.log").write_text("changed\n", encoding="utf-8")
        with self.assertRaisesRegex(regression.ManifestError, "modified artifact"):
            regression.verify(self.root)
        (self.root / "fixeda.log").unlink()
        with self.assertRaisesRegex(regression.ManifestError, "missing artifacts"):
            regression.verify(self.root)

    def test_unlisted_or_symlink_artifact_is_rejected(self):
        self.seal()
        (self.root / "extra.log").write_text("not sealed\n", encoding="utf-8")
        with self.assertRaisesRegex(regression.ManifestError, "unexpected artifacts"):
            regression.verify(self.root)
        (self.root / "extra.log").unlink()
        (self.root / "link").symlink_to(self.root / "console.txt")
        with self.assertRaisesRegex(regression.ManifestError, "symlink not allowed"):
            regression.verify(self.root)

    def test_escape_paths_and_invalid_metadata_are_rejected(self):
        with self.assertRaisesRegex(regression.ManifestError, "escapes trial"):
            self.seal(console_logs=["../console.txt"])
        with self.assertRaisesRegex(regression.ManifestError, "40-digit"):
            self.seal(commit="abc")
        bad = self.seal()
        bad["artifacts"]["../outside"] = {"size": 0, "sha256": "0" * 64}
        (self.root / "manifest.json").write_text(json.dumps(bad), encoding="utf-8")
        with self.assertRaisesRegex(regression.ManifestError, "escapes trial"):
            regression.verify(self.root)

    def test_task7_and_task9_dispatch_after_manifest_verification(self):
        self.seal(suite="task7")
        args7 = SimpleNamespace(root=self.root, manifest=None, require_hardware=True)
        with patch.object(regression.subprocess, "call", return_value=0) as call:
            self.assertEqual(regression.check_task7(args7), 0)
            command = call.call_args.args[0]
            self.assertTrue(command[2].endswith("task7/verify.py"))
            self.assertEqual(command[-1], "--require-hardware")
        (self.root / "fixeda.log").write_text("changed\n", encoding="utf-8")
        with patch.object(regression.subprocess, "call", return_value=0) as call:
            with self.assertRaises(regression.ManifestError):
                regression.check_task7(args7)
            call.assert_not_called()
        self.seal(suite="task9")
        args9 = SimpleNamespace(root=self.root, manifest=None, cases=self.root / "cases",
                                require_health=True)
        with patch.object(regression.subprocess, "call", return_value=0) as call:
            self.assertEqual(regression.check_task9(args9), 0)
            command = call.call_args.args[0]
            self.assertTrue(command[2].endswith("rock-4d-vdpu383/replay.py"))
            self.assertEqual(command[-1], "--require-health")


if __name__ == "__main__":
    unittest.main()
