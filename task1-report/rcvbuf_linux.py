#!/usr/bin/env python3
"""Linux loopback baseline for the SO_RCVBUF behaviour of task 1.

Run:  python3 rcvbuf_linux.py
It prints the requested value, the value getsockopt reports back, and how many
datagrams each receive buffer actually held before the reader drained it.
"""
import socket
import time

SO_RCVBUF = socket.SO_RCVBUF
LOOP = "127.0.0.1"
PKT = 1000
N = 200
BATCH = b"x" * PKT


def make_rcv(requested):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, SO_RCVBUF, requested)
    got = s.getsockopt(socket.SOL_SOCKET, SO_RCVBUF)
    s.bind((LOOP, 0))
    s.setblocking(False)
    return s, got


def drain(s):
    packets = total = 0
    while True:
        try:
            data = s.recv(65536)
        except BlockingIOError:
            break
        packets += 1
        total += len(data)
    return packets, total


small, small_got = make_rcv(8192)
large, large_got = make_rcv(131072)
print(f"req=8192   readback={small_got}")
print(f"req=131072 readback={large_got}")

sender = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for receiver in (small, large):
    for _ in range(N):
        sender.sendto(BATCH, receiver.getsockname())
time.sleep(0.2)

n_small, b_small = drain(small)
n_large, b_large = drain(large)
print(f"small (req 8192):    packets={n_small} bytes={b_small}")
print(f"large (req 131072):  packets={n_large} bytes={b_large}")

# Shrink: data queued before the shrink must survive it.
shrunk = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
shrunk.setsockopt(socket.SOL_SOCKET, SO_RCVBUF, 131072)
shrunk.bind((LOOP, 0))
shrunk.setblocking(False)
for i in range(50):
    sender.sendto(f"{i:04d}".encode() + b"-" * (PKT - 5), shrunk.getsockname())
time.sleep(0.1)
shrunk.setsockopt(socket.SOL_SOCKET, SO_RCVBUF, 8192)
print("shrunk readback:", shrunk.getsockopt(socket.SOL_SOCKET, SO_RCVBUF))
n_shrunk, b_shrunk = drain(shrunk)
print(f"after shrink: packets={n_shrunk} bytes={b_shrunk}")
