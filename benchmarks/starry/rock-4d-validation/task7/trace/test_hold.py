"""Synthetic traces for the retained mapping test."""
import contextlib
from io import StringIO
import unittest

import check_hold as hold

H = 27
PID = 42
SIZE = 8 * 1024**2
MARK = 0x484f4c44
MAPPED = (500, 600, 700, 800, 1, 4096, SIZE)
FIRST = (1, PID, 1, 1_010_000, 2_000_000, 2_100_000)
NEXT = (1, PID, 1, 1_104_000_000, 1_104_010_000, 1_104_015_000)
CLOSE = (1_000_000, 1_200_000, 1_230_000, 2_200_000, 1_103_000_000, 0)
UNMAP = (102_200_000, 102_300_000, 102_400_000, MARK, MARK ^ 0xffffffff)
ROWS = [
    (1, PID, 1, 10, 18, 19), (1, PID, 1, 22, 0, 23),
    (1, PID, 1, 36, 0, 38), (1, PID, 1, 42, 48, 49),
    (3, 550, H, SIZE, PID, 0),
    (2, 720, 0, 0, 0, 0), (2, 1_000_100, 0, 0, 0, 0),
    (7, 1_220_000, H, 0, 0, 0),
    FIRST, (4, 102_350_000, H, SIZE, 0, 0), (5, 102_370_000, H, SIZE, 0, 0), NEXT,
]


def witness(rows=ROWS, close=CLOSE, unmap=UNMAP, mapped=MAPPED):
    jobs = [("hold", 0, *item[2:]) for item in (FIRST, NEXT)]
    with contextlib.redirect_stdout(StringIO()):
        return hold.witness(rows, PID, jobs, close, mapped, unmap)


class Windows(unittest.TestCase):
    def test_good(self):
        self.assertEqual(witness(), H)

    def test_intervening_request(self):
        for time in (1_220_000, 4_000_000, 102_315_000, 103_000_000):
            with self.subTest(time), self.assertRaises(ValueError):
                witness(rows=ROWS + [(2, time, 0, 0, 0, 0)])

    def test_premature_release(self):
        with self.assertRaises(ValueError):
            witness(rows=[(e[0], 1_240_000, *e[2:]) if e[0] in (4, 5) else e for e in ROWS])

    def test_missed_window(self):
        with self.assertRaises(ValueError):
            witness(close=(*CLOSE[:2], 2_050_000, *CLOSE[3:]))

    def test_missing_drop(self):
        for kind in (3, 4, 5, 7):
            with self.subTest(kind), self.assertRaises(ValueError):
                witness(rows=[e for e in ROWS if e[0] != kind])

    def test_wrong_handle(self):
        for kind in (3, 4, 5, 7):
            with self.subTest(kind), self.assertRaises(ValueError):
                witness(rows=[(*e[:2], H+1, *e[3:]) if e[0] == kind else e for e in ROWS])

    def test_mapping_not_attested(self):
        with self.assertRaises(ValueError):
            witness(mapped=(*MAPPED[:5], 8192, SIZE))
        with self.assertRaises(ValueError):
            witness(unmap=(*UNMAP[:4], 0))
        with self.assertRaises(ValueError):
            witness(rows=[e for e in ROWS if e[1]!=720])

    def test_incomplete_quiet_interval(self):
        with self.assertRaises(ValueError):
            witness(close=(*CLOSE[:4], 200_000_000, 0))

    def test_dropped_after_unmap(self):
        with self.assertRaises(ValueError):
            witness(rows=[(e[0], 102_410_000, *e[2:]) if e[0] == 5 else e for e in ROWS])

if __name__ == "__main__":
    unittest.main()
