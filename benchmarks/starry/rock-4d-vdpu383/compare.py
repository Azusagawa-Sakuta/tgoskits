"""Fail closed on missing, out-of-order, corrupt or mismatched VDPU383 frames."""
import argparse
import hashlib
from pathlib import Path
import re


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read_log(path):
    return re.sub(r'\x1b\[[0-9;]*[mn]', '', path.read_bytes().decode(errors='replace'))


def compare(clip, raw, software, hardware):
    digest = hashlib.sha256(clip).hexdigest()
    size, count = 320 * 192 * 3 // 2, 12
    if raw is not None:
        require(len(raw) == size * count, 'NV12 size')
    recorded = re.findall(r'SW_HASH (\d+) ([a-f0-9]{64})', software)
    if recorded or raw is None:
        require([int(row[0]) for row in recorded] == list(range(count)), 'software hash order')
        require(len(recorded) == software.count('SW_HASH '), 'incomplete software hashes')
        require(re.findall(r'([a-f0-9]{64})  clip\.h264', software) == [digest],
                'software input digest')
    if recorded and raw is not None:
        require(re.findall(r'([a-f0-9]{64})  sw\.nv12', software) ==
                [hashlib.sha256(raw).hexdigest()], 'software pixel buffer digest')
    require(len(set(row[1] for row in recorded)) == len(recorded), 'duplicate patterns')
    require(re.findall(r'VDPU383_INPUT sha256=([a-f0-9]{64})', hardware) == [digest],
            'missing, duplicate or wrong input hash')
    require('VDPU383_FAIL' not in hardware, 'hardware reported an error')
    sw = re.findall(r'SW_DONE frames=12 format=NV12 width=320 height=192 elapsed_ns=(\d+) process_ns=(-?\d+) rusage_ns=(-?\d+)', software)
    require(len(sw) == 1, 'expected one software run')
    wall, proc, usage = map(int, sw[0])
    require(wall > 0 and max(proc, usage) > 0, 'missing process CPU time')
    cpu = proc if proc > 0 else usage
    hw = re.findall(r'VDPU383_DONE frames=(\d+) format=NV12 busy_ns=(\d+)', hardware)
    require(len(hw) == 1 and int(hw[0][0]) == count, 'hardware completion count')
    pattern = (r'VDPU383_FRAME index=(\d+) width=320 height=192 bytes=92160 '
               r'irq=(0x[0-9a-f]+) ns=(\d+) sha256=([0-9a-f]{64})')
    results = re.findall(pattern, hardware)
    require(len(results) == hardware.count('VDPU383_FRAME ') == count, 'hardware frame count or format')
    total = 0
    mismatches = []
    for index, (num, irq, elapsed, sha) in enumerate(results):
        ref = recorded[index][1] if raw is None else hashlib.sha256(
            raw[index * size:(index + 1) * size]).hexdigest()
        if recorded:
            require(recorded[index][1] == ref, f'software digest at frame {index}')
        require(index == int(num), f'order at frame {index}')
        require((int(irq, 16) & 0x83ff) == 1, f'link error on frame {index}')
        if ref != sha:
            mismatches.append(index)
        require(int(elapsed) > 0, f'invalid timing on frame {index}')
        total += int(elapsed)
        print(f'frame={index:02} status={irq} ns={elapsed} equal={ref == sha} sw={ref} hw={sha}')
    require(total == int(hw[0][1]), 'elapsed sum')
    print(f'completed={count} equal={count-len(mismatches)} 320x192 NV12 clip_sha256={digest}')
    print(f'SW wall_ns={wall} cpu_ns={cpu} busy_percent={100*cpu/wall:.2f}')
    samples = re.findall(r'VDPU383_CPU index=(\d+) task_ns=(\d+)(?=\s|$)', hardware)
    valid = (len(samples) == hardware.count('VDPU383_CPU') == count and
             all(int(n) == i and 0 < int(ns) <= int(results[i][2])
                 for i, (n, ns) in enumerate(samples)))
    if valid:
        thread = sum(int(ns) for _, ns in samples)
        print(f'HW synchronous_poll_ns={total} task_cpu_ns={thread} '
              f'busy_percent={100*thread/total:.2f}')
        # Both paths use CPU time over the same nominal playback interval.
        video_ns = count * 1e9 / 24
        print(f'24fps one_core_estimate SW={100*cpu/video_ns:.3f}% '
              f'HW={100*thread/video_ns:.3f}%')
    else:
        print(f'HW synchronous_poll_ns={total} task_cpu_ns=unavailable')
    require(not mismatches, f'pixel mismatch on frames {mismatches}')
    require('ARCEOS_PANIC_EMERGENCY' not in hardware, 'kernel panic in capture')
    require(valid, 'missing, out-of-order or invalid hardware thread CPU samples')
    require(hardware.count('VDPU383_WARMUP') == 1 and
            re.search(r'VDPU383_WARMUP luma_ok=1(?=\s|$)', hardware) and
            hardware.index('VDPU383_WARMUP') < hardware.index('VDPU383_INPUT'),
            'missing, bad or late priming job')
    print('PASS')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    for arg in ('clip', 'reference_nv12', 'software_log', 'hardware_log'):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    pixels = None if str(args.reference_nv12) == '-' else args.reference_nv12.read_bytes()
    try:
        compare(args.clip.read_bytes(), pixels,
                read_log(args.software_log), read_log(args.hardware_log))
    except ValueError as exc:
        raise SystemExit(f'FAIL {exc}') from exc
