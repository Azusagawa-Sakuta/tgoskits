"""Run after R4_UDP_READY on the directly connected ROCK 4D."""

import argparse
import socket
import struct
import time
from functools import lru_cache
from typing import NamedTuple

FIRST_WAIT = 5.0
TRANSFER = 3.0
TAIL = 0.250
STREAM_SECONDS = 30
STREAM_SIZE = 1200
STREAM_INTERVAL_US = STREAM_SIZE * 8 // 50  # 50 Mbps
STREAM_COUNT = STREAM_SECONDS * 1_000_000 // STREAM_INTERVAL_US


class Profile(NamedTuple):
    count: int
    size: int
    interval_us: int
    timed: bool = False


PROFILES = {
    "standard": Profile(256, 1024, 3000),
    "small": Profile(100, 512, 3000),
    "throughput": Profile(STREAM_COUNT, STREAM_SIZE, STREAM_INTERVAL_US, True),
}


@lru_cache(maxsize=512)
def payload(low_byte, direction, size):
    return bytes((j * 13 + low_byte * 7 + direction) & 255 for j in range(4, size))


def packet(seq, direction, size):
    return struct.pack("!I", seq) + payload(seq & 255, direction, size)


def send_packets(sock, profile):
    start = time.perf_counter()
    tx = 0
    for seq in range(profile.count):
        data = packet(seq, 17, profile.size)
        due = start + seq * profile.interval_us / 1_000_000
        wait = due - time.perf_counter()
        if wait > 0:
            if profile.timed:
                # Windows sleep can overshoot a 192 us period by several ms.
                # Pace against the original clock without extending the test.
                while time.perf_counter() < due:
                    pass
            else:
                time.sleep(wait)
        if profile.timed and time.perf_counter() >= start + STREAM_SECONDS:
            break
        if sock.send(data) != profile.size:
            raise OSError("short UDP send")
        tx += 1
    return tx


def receive_packets(sock, profile):
    seen = bytearray(profile.count)
    rx = dup = bad = late = 0
    start = None
    deadline = time.perf_counter() + FIRST_WAIT
    while True:
        remaining = deadline - time.perf_counter()
        if remaining <= 0:
            break
        sock.settimeout(remaining)
        try:
            buf = sock.recv(65535)
        except socket.timeout:
            break
        now = time.perf_counter()
        if now >= deadline:
            break
        if start is None:
            start = now
            deadline = start + (STREAM_SECONDS + TAIL if profile.timed else TRANSFER)
        if len(buf) != profile.size:
            bad += 1
            continue
        seq, = struct.unpack_from("!I", buf)
        if seq >= profile.count or buf != packet(seq, 73, profile.size):
            bad += 1
        elif seen[seq]:
            dup += 1
        else:
            seen[seq] = 1
            rx += 1
            if profile.timed and now - start >= STREAM_SECONDS:
                late += 1
            if not profile.timed and rx == profile.count:
                deadline = now + TAIL
    return rx, dup, bad, late


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=PROFILES, nargs="?", default="standard")
    parser.add_argument("--pc", default="169.254.63.129")
    parser.add_argument("--board", default="169.254.63.130")
    args = parser.parse_args()
    profile = PROFILES[args.profile]
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.bind((args.pc, 46378))
            sock.connect((args.board, 46379))
            tx = send_packets(sock, profile)
            rx, dup, bad, late = receive_packets(sock, profile)
    except OSError as error:
        parser.error(str(error))

    missing = profile.count - rx
    ok = tx == profile.count and not dup and not bad
    summary = (f"PC rx={rx} tx={tx} missing={missing} dup={dup} bad={bad} "
               f"profile={args.profile} size={profile.size}")
    if profile.timed:
        bits = (rx - late) * profile.size * 8
        mbps = bits / (STREAM_SECONDS * 1_000_000)
        summary += (f" seconds={STREAM_SECONDS} late={late} rx_mbps={mbps:.6f} "
                    f"loss_pct={100 * missing / profile.count:.6f}")
        ok = ok and mbps >= 49 and missing * 100 <= profile.count
    else:
        ok = ok and not missing
    print(summary)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
