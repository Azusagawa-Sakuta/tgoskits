"""Synthetic converter tests only. No device or model accesses."""
import tempfile
import unittest
from pathlib import Path

from convert import convert


class Conversion(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for group in ("same", "split", "busy"):
            events = []
            for i, tag in enumerate(("busy",) if group == "busy" else (group+"a", group+"b")):
                pid = i+1
                mask = 1+i if group == "split" else 1
                start = 200 if tag == "sameb" else 100
                text = (f"META {tag} {pid} A {mask} 1 run\n"
                        f"R 0 30 40 500 520 3588000 1 1 0\n")
                events.append(f"1 {pid} {mask} {start} {start+50} {start+60}")
                if group == "busy":
                    text += "CLOSE 80 110 140 180 400 0\n"
                    events = ["3 20 50 8388608 1 0", "2 90 0 0 0 0", "7 113 50 0 0 0",
                              "4 114 50 8388608 0 0", "5 125 50 8388608 0 0"]+events
                (self.root / (tag+".log")).write_text(text)
            raw = f"T07 1 {len(events)}\n"+''.join(f"{i} {row}\n" for i,row in enumerate(events))
            (self.root / (group+".raw")).write_text(raw)

    def mutate(self, old, new):
        path = self.root / "busy.raw"
        data = path.read_text()
        self.assertIn(old, data)
        path.write_text(data.replace(old,new,1))

    def test_real_fields_only(self):
        convert(self.root)
        self.assertIn("busy,0,1,100,150,160", (self.root/"hardware.csv").read_text())
        self.assertIn("Operational,114,125,0,8388608", (self.root/"reclaim.csv").read_text())

    def test_first_poll_complete_keeps_original_job(self):
        path = self.root / "same.raw"
        path.write_text(path.read_text().replace(" 250 260", " 0 260"))
        convert(self.root)
        output = (self.root / "hardware.csv").read_text().splitlines()
        self.assertEqual(output[0], "tag,frame,mask,start_ns,end_ns,done_ns")
        self.assertEqual(len(output), 6)
        self.assertIn("sameb,0,1,200,0,260", output)

    def test_invalid_bounds_are_not_first_poll_completion(self):
        for row in (" 100 160", " 161 160", " 150 181", " 150 530"):
            with self.subTest(row=row):
                self.mutate(" 150 160", row)
                with self.assertRaises(ValueError):
                    convert(self.root)
                self.mutate(row, " 150 160")

    def test_rejects_incomplete_or_ambiguous_evidence(self):
        for old,new in ((" 150 160"," 0 160"),(" 5 125"," 5 405"),("2 90 0","2 192 0"),
                        (" 7 113 50"," 7 113 55"),("T07 1 6","T07 1 8"),(" 1 1 1 100"," 9 1 1 100")):
            self.mutate(old,new)
            with self.assertRaises(ValueError):
                convert(self.root)
            self.assertFalse((self.root/"hardware.csv").exists())
            self.mutate(new,old)

    def test_quarantine_charges_each_direct_handle_once(self):
        self.mutate("4 114 50 8388608","6 114 50 12582912")
        self.mutate("5 125 50 8388608","6 125 50 12582912")
        with self.assertRaisesRegex(ValueError, "Quarantined"):
            convert(self.root)
        self.assertIn("busy,8388608", (self.root/"quarantine.csv").read_text())
        self.assertFalse((self.root/"reclaim.csv").exists())


if __name__ == "__main__":
    unittest.main()
