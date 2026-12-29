#!/usr/bin/env python3
"""Derive a compact summary from the archived quiet mixed-UDP baseline raw logs.

The original supervisor lost the serial connection before it wrote summary.json;
the workers had already emitted their final `RB {"event":"end",...}` records.
This script records only facts present in those raw files and keeps the full
per-file SHA-256 list so the derivation can be replayed.
"""
import hashlib
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
RUNS = ROOT / 'raw' / 'round-0001'


def main():
    end_events = {}
    for path in sorted(RUNS.glob('w*-g0.log')):
        ends = []
        for line in path.read_text(errors='replace').splitlines():
            if line.startswith('RB '):
                try:
                    event = json.loads(line[3:])
                except json.JSONDecodeError:
                    continue
                if event.get('event') == 'end':
                    ends.append(event)
        if ends:
            end_events[path.name] = ends[-1]
    nodes = {}
    for name, event in end_events.items():
        for node in event['nodes']:
            nodes[node['name']] = {
                'worker_log': name,
                'sent': node['sent'],
                'inputs': {
                    edge: {'received': stats['received'], 'gaps': stats['gaps']}
                    for edge, stats in node['inputs'].items()
                },
            }
    manifest = json.loads((ROOT / 'raw' / 'manifest.json').read_text())
    camera = nodes['camera']
    vision = nodes['vision']
    result = {
        'status': 'FAIL',
        'kind': 'raw-log derived summary (no supervisor summary.json was written)',
        'run_id': manifest['run_id'],
        'config': {k: manifest['config'][k] for k in (
            'mode', 'transport', 'qos', 'workload', 'processes', 'duration', 'depth')},
        'nodes': nodes,
        'camera_sent': camera['sent'],
        'vision_camera_received': vision['inputs']['camera']['received'],
        'raw_sha256': {
            str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in sorted((ROOT / 'raw').rglob('*')) if p.is_file()
        },
        'source_scripts': {
            'release_tarball': 'robot-bench-humble-arm64.tar.xz',
            'workload.py': '73e33f474c78eed8d9873a6668481881360ec2bf9cd59ec427ac372627c803ce',
            'bench.py': 'c84b2fd267d60741ce1c34c1bb8c515c7e7f02d10afebab3a7310300b89d2ca8',
            'verify.py': '7668556af79ecf7eef68afefcef7ef5f9a7ad2b71c2fe4dae9332fc75d7d4280',
        },
    }
    (ROOT / 'derived-summary.json').write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps({k: result[k] for k in ('status', 'camera_sent',
                                              'vision_camera_received')}, indent=2))


if __name__ == '__main__':
    sys.exit(main())
