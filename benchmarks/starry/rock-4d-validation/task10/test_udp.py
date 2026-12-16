"""Exercise both command-line endpoints on Linux loopback. No board required."""

import argparse
import select
import socket
import struct
import subprocess
import sys
import time
import unittest
from pathlib import Path

LOCAL = "127.0.0.1"
BOARD = "./udp-r4-host"
THROUGHPUT = False
PC = [sys.executable, "-B", str(Path(__file__).with_name("udp-pc.py")),
      "--pc", LOCAL, "--board", LOCAL]


def packet(seq, direction):
    return struct.pack("!I", seq) + bytes(
        (13 * i + 7 * seq + direction) % 256 for i in range(4, 1024)
    )


def start_board(profile=None):
    process = subprocess.Popen(
        [BOARD, LOCAL, LOCAL] + ([profile] if profile else []),
        stdout=subprocess.PIPE, text=True
    )
    if (not select.select([process.stdout], [], [], 5)[0]
            or process.stdout.readline().strip() != "R4_UDP_READY"):
        process.kill()
        process.communicate()
        raise RuntimeError("Board tool failed to bind the loopback port")
    return process


def inject(side, frames):
    # Replace just the peer, preserving the receiver's real socket and clock.
    board = side == "BOARD"
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        peer.bind((LOCAL, 46378 if board else 46379))
        receiver = (LOCAL, 46379 if board else 46378)
        peer.settimeout(5)
        process = start_board() if board else subprocess.Popen(
            PC, stdout=subprocess.PIPE, text=True
        )
        try:
            if not board:
                for _ in range(256):
                    peer.recv(65535)
            for i, frame in enumerate(frames):
                if i and i % 16 == 0:
                    time.sleep(0.015)  # Pace bursts below the socket queue capacity.
                peer.sendto(frame, receiver)
            output, _ = process.communicate(timeout=8)
            return process.returncode, output.strip()
        finally:
            if process.poll() is None:
                process.kill()
                process.communicate()


class TestUDP(unittest.TestCase):
    def test_receiver(self):
        for side, direction in (("BOARD", 17), ("PC", 73)):
            frames = [packet(n, direction) for n in reversed(range(256))]
            last = frames[-1]
            corrupt = last[:-1] + bytes([last[-1] ^ 1])
            for case, data, missing, dup, bad in [
                ("reordered", frames, 0, 0, 0),
                ("loss", frames[:-1], 1, 0, 0),
                ("corrupt", frames[:-1] + [corrupt], 1, 0, 1),
                ("duplicate", [frames[0]] + frames, 0, 1, 0),
                ("bad length", [last[:-1], last + b"x"] + frames, 0, 0, 2),
                ("tail", frames + [last, last + b"x", b"", corrupt,
                                   packet(256, direction)], 0, 1, 4),
            ]:
                with self.subTest(side=side, case=case):
                    code, output = inject(side, data)
                    expected = (f"{side} rx={256 - missing} tx=256 missing={missing} "
                                f"dup={dup} bad={bad}")
                    self.assertIn(expected, output)
                    self.assertEqual(code, int(bool(missing or dup or bad)), output)

    def test_pair(self):
        profiles = [("standard", 256), ("small", 100)]
        if THROUGHPUT:
            profiles.append(("throughput", 156250))
        for profile, count in profiles:
            with self.subTest(profile=profile):
                board = start_board(profile)
                try:
                    pc = subprocess.run(PC + [profile], capture_output=True,
                                        text=True, timeout=75)
                    output, _ = board.communicate(timeout=8)
                    print(profile, output.strip(), pc.stdout.strip(), sep="\n", flush=True)
                    for side, code, text in [("BOARD", board.returncode, output),
                                             ("PC", pc.returncode, pc.stdout)]:
                        self.assertEqual(code, 0, text + pc.stderr)
                        if profile == "throughput":
                            stats = dict(field.split("=") for field in text.split()[1:])
                            self.assertEqual(int(stats["tx"]), count)
                            self.assertEqual(int(stats["size"]), 1200)
                            self.assertEqual(int(stats["seconds"]), 30)
                            self.assertEqual(int(stats["rx"]) + int(stats["missing"]), count)
                            self.assertGreaterEqual(float(stats["rx_mbps"]), 49)
                            self.assertLessEqual(float(stats["loss_pct"]), 1)
                        else:
                            self.assertIn(
                                f"{side} rx={count} tx={count} missing=0 dup=0 bad=0", text
                            )
                finally:
                    if board.poll() is None:
                        board.kill()
                        board.communicate()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("board", help="path to a native build of udp-r4.c")
    parser.add_argument("--throughput", action="store_true",
                        help="also exercise the 60-second performance profile")
    args, tests = parser.parse_known_args()
    BOARD, THROUGHPUT = args.board, args.throughput
    unittest.main(argv=[sys.argv[0], *tests], verbosity=2)
