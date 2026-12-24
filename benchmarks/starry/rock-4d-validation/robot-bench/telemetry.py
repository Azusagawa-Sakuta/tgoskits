"""Best-effort Linux/Starry telemetry. Unavailable measurements are None.

Memory availability, loopback traffic and /dev/shm entry counts are system-wide.
RSS (including shared pages), threads, FDs and socket FDs sum observed children.
"""

import os
from pathlib import Path
import time


_PROC = Path('/proc')
_SHM = Path('/dev/shm')
_TOTALS = ('rss_kib', 'threads', 'fds', 'sockets', 'cpu_ticks')


def _sysconf(name):
    try:
        value = os.sysconf(name)
        return value if value > 0 else None
    except (OSError, ValueError):
        return None


def _number(fields, index):
    try:
        value = int(fields[index])
        return value if value >= 0 else None
    except (ValueError, IndexError):
        return None


def _row(path, key):
    try:
        for line in path.read_bytes().splitlines():
            name, _, values = line.partition(b':')
            if name.strip() == key:
                return values.split()
    except OSError:
        pass
    return []


def _process(pid, page_size):
    root = _PROC / str(pid)
    try:
        # Field 2 (comm) can contain spaces and ')'. The suffix starts at field 3.
        stat = (root / 'stat').read_bytes().rpartition(b')')[2].split()
    except OSError:
        if not root.is_dir():
            return None
        stat = []
    user, system = _number(stat, 11), _number(stat, 12)
    pages = _number(stat, 21)
    fds = sockets = None
    try:
        directory = root / 'fd'
        names = [name for name in os.listdir(directory) if name.isdigit()]
        fds = len(names)
        sockets = sum(os.readlink(directory / name).startswith('socket:') for name in names)
    except OSError:
        pass  # An FD can disappear between listdir and readlink.
    return dict(pid=pid, start_ticks=_number(stat, 19),
                utime_ticks=user, stime_ticks=system,
                cpu_ticks=None if None in (user, system) else user + system,
                rss_kib=None if None in (pages, page_size) else pages * page_size // 1024,
                threads=_number(stat, 17), fds=fds, sockets=sockets)


def snapshot(pids):
    """Collect each distinct PID once. Empty groups have zero process totals."""
    now = time.monotonic_ns()
    page_size = _sysconf('SC_PAGE_SIZE')
    requested = sorted(set(pids))
    processes = [p for pid in requested if (p := _process(pid, page_size)) is not None]
    observed = [p['pid'] for p in processes]
    totals = {}
    for key in _TOTALS:
        values = [p[key] for p in processes]
        totals[key] = None if None in values else sum(values)
    mem = _row(_PROC / 'meminfo', b'MemAvailable')
    lo = _row(_PROC / 'net/dev', b'lo')
    try:
        shm_count = len(os.listdir(_SHM))
    except OSError:
        shm_count = None
    return dict(monotonic_ns=now, ticks_per_second=_sysconf('SC_CLK_TCK'),
                pids=observed, missing_pids=sorted(set(requested) - set(observed)),
                processes=processes, mem_available_kib=_number(mem, 0),
                lo_rx_bytes=_number(lo, 0), lo_tx_bytes=_number(lo, 8),
                shm_count=shm_count, **totals)


def delta(before, after):
    """Return signed changes. CPU is per core (100% = one busy core).

    Starry may leave both CPU counters at zero. A zero tick difference is
    preserved as evidence but cannot establish a CPU percentage.
    """
    changes = {}
    for key in ('mem_available_kib', 'lo_rx_bytes', 'lo_tx_bytes', 'shm_count', *_TOTALS):
        a, b = before[key], after[key]
        changes[key] = None if None in (a, b) else b - a
    elapsed = after['monotonic_ns'] - before['monotonic_ns']
    changes.update(elapsed_ns=elapsed, cpu_percent=None)
    if (not before['pids'] or before['pids'] != after['pids'] or
            before['missing_pids'] or after['missing_pids']):
        changes['cpu_ticks'] = None
        return changes
    for a, b in zip(before['processes'], after['processes']):
        if (a['start_ticks'] is None or a['start_ticks'] != b['start_ticks'] or
                any(None in (a[k], b[k]) or b[k] < a[k] for k in ('utime_ticks', 'stime_ticks'))):
            changes['cpu_ticks'] = None
            return changes
    hz = before['ticks_per_second']
    if changes['cpu_ticks'] and elapsed > 0 and hz and hz == after['ticks_per_second']:
        changes['cpu_percent'] = 100 * changes['cpu_ticks'] * 1_000_000_000 / (elapsed * hz)
    return changes
