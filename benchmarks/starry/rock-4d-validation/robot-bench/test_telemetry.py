"""Offline tests using synthetic /proc and /dev/shm trees."""

import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import telemetry


class TelemetryTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.proc = Path(tmp.name) / 'proc'
        self.shm = Path(tmp.name) / 'shm'
        (self.proc / 'net').mkdir(parents=True)
        self.shm.mkdir()
        for mock in (patch.object(telemetry, '_PROC', self.proc),
                     patch.object(telemetry, '_SHM', self.shm),
                     patch.object(telemetry.os, 'sysconf', {'SC_PAGE_SIZE': 4096,
                                                            'SC_CLK_TCK': 100}.get)):
            mock.start()
            self.addCleanup(mock.stop)

    def process(self, pid, user=0, system=0, start=0):
        root = self.proc / str(pid)
        (root / 'fd').mkdir(parents=True, exist_ok=True)
        # Field 14 starts after the state and ten numeric fields.
        (root / 'stat').write_text(f'{pid} (robot ) worker) S ' + '0 ' * 10 +
                                   f'{user} {system} 0 0 20 0 3 0 {start} 10665984 153 0\n')
        return root

    def system(self, mem, rx, tx):
        (self.proc / 'meminfo').write_text(f'MemFree:  22 kB\nMemAvailable:  {mem} kB\n')
        (self.proc / 'net/dev').write_text(f'eth0: 19\n    lo: {rx} 0 0 0 0 0 0 0 {tx} 0\n')

    def test_lifecycle(self):
        self.system(8000, 200, 300)
        before = telemetry.snapshot([])
        self.system(7250, 210, 325)
        (self.shm / 'dds').touch()
        fd = self.process(42) / 'fd'
        (fd / '0').symlink_to('/dev/null')
        (fd / '4').symlink_to('socket:[810]')
        self.process(8)
        active = telemetry.snapshot(iter([42, 8, 42]))
        self.assertEqual(active['pids'], [8, 42])
        self.assertEqual(active['rss_kib'], 2 * 153 * 4)
        self.assertEqual(active['threads'], 6)
        self.assertEqual(active['fds'], 2)
        self.assertEqual(active['sockets'], 1)
        diff = telemetry.delta(before, active)
        self.assertIsNone(diff['cpu_percent'])
        self.assertEqual(diff['lo_rx_bytes'], 10)
        self.assertEqual(diff['lo_tx_bytes'], 25)
        self.assertEqual(diff['mem_available_kib'], -750)
        self.assertEqual(diff['shm_count'], 1)
        (self.shm / 'dds').unlink()
        after = telemetry.snapshot([])
        self.assertEqual(telemetry.delta(active, after)['fds'], -2)
        self.assertEqual(telemetry.delta(before, after)['shm_count'], 0)

    def test_activity(self):
        self.process(10, 30, 20)
        self.process(12)
        before = json.loads(json.dumps(telemetry.snapshot([12, 10])))
        self.process(10, 50, 25)
        self.process(12, 100)
        after = telemetry.snapshot([10, 12])
        after['monotonic_ns'] = before['monotonic_ns'] + 1_000_000_000
        diff = telemetry.delta(before, after)
        self.assertEqual(diff['cpu_ticks'], 125)
        self.assertEqual(diff['cpu_percent'], 125.0)
        json.dumps(diff, allow_nan=False)
        for key, value in [('ticks_per_second', None), ('monotonic_ns', before['monotonic_ns'])]:
            self.assertIsNone(telemetry.delta(before, {**after, key: value})['cpu_percent'])

    def test_static_ticks_reuse_and_reset(self):
        self.process(10)
        before = telemetry.snapshot([10])
        diff = telemetry.delta(before, telemetry.snapshot([10]))
        self.assertEqual(diff['cpu_ticks'], 0)
        self.assertIsNone(diff['cpu_percent'])
        self.process(10, 20, 5, start=40)
        active = telemetry.snapshot([10])
        self.assertIsNone(telemetry.delta(before, active)['cpu_percent'])
        self.process(10, 25, 4, start=40)
        self.assertIsNone(telemetry.delta(active, telemetry.snapshot([10]))['cpu_percent'])
        self.assertIsNone(telemetry.delta(active, telemetry.snapshot([10, 99]))['cpu_percent'])

    def test_missing_counters(self):
        self.shm.rmdir()
        root = self.process(10)
        (root / 'stat').write_text('10 (truncated) S\n')
        (root / 'fd/3').touch()  # Unreadable as an FD symlink.
        s = telemetry.snapshot([10, 99])
        self.assertEqual(s['pids'], [10])
        self.assertEqual(s['missing_pids'], [99])
        self.assertEqual(s['fds'], 1)
        diff = telemetry.delta(s, s)
        for key in ('mem_available_kib', 'lo_rx_bytes', 'lo_tx_bytes', 'shm_count',
                    'rss_kib', 'threads', 'sockets', 'cpu_ticks'):
            self.assertIsNone(s[key], key)
            self.assertIsNone(diff[key], key)


if __name__ == '__main__':
    unittest.main()
