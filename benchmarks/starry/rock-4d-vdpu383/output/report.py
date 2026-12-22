"""Validate issue #48 captures before calculating any performance claims."""
import argparse
import csv
import hashlib
import math
from pathlib import Path
from statistics import mean, median
import sys

# Reuse the strict /proc/vdpu383 parser from the multi-resolution benchmark.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from counters import parse_snapshot

CASES = [(kind, cpu) for cpu in ("0", "4", "default") for kind in ("ip", "idr")]
STAGES = ("submit", "wait", "layout", "start", "rows", "end", "release")
METRICS = (*STAGES, "copy", "total", "cpu", "p95", "fps")


def require(test, message):
    if not test:
        raise ValueError(message)


def measure(frames, cpu_ns):
    cols = list(zip(*frames, strict=True))
    total = sorted(sum(f) for f in frames)
    result = dict(zip(STAGES, (mean(c) / 1e6 for c in cols), strict=True))
    result.update(copy=mean(sum(f[2:6]) for f in frames) / 1e6,
                  total=mean(total) / 1e6, cpu=cpu_ns / len(frames) / 1e6,
                  p95=total[math.ceil(len(frames) * .95) - 1] / 1e6,
                  fps=1e9 / mean(total))
    return result


def parse(text, mode, kind, core):
    lines = iter(text.splitlines())

    def line(tag, n):
        fields = next(lines, "").split()
        require(len(fields) == n + 1 and fields[0] == tag, f"expected {tag}, got {fields}")
        return fields[1:]

    def observe(a, b):
        require(0 <= a < 8 and 0 <= b < 8, "invalid RK3576 core")
        require(core == "default" or str(a) == str(b) == core, "pinned CPU changed")

    def counters(tag, session):
        fields = line(tag, 10)
        require(fields[0] == str(session) and fields[6:9] == ["true", "false", "0"],
                "unavailable, faulted or retained buffers")
        values = tuple(map(int, fields[1:6]))
        fds = int(fields[-1])
        require(min(values) >= 0 and fds > 0, "invalid snapshot")
        return values, fds

    require(line("run", 6) == [mode, kind, core, "1920", "1080", "3110400"], "wrong run")
    reports, micro, warnings = [], [], []
    prev, prev_fds, layout = None, None, None
    for session in range(3):
        before, initial = counters("before", session)
        if prev is None:
            first = before
        else:
            require(prev == before and prev_fds == initial, "counter or fd discontinuity")
        samples, cpu_ns, cpus = [], 0, set()
        for r in range(5):
            s, index, used = map(int, line("round", 3))
            require((s, index) == (session, r) and used > 0, "bad round or CPU time")
            records, actual = [], set()
            for i in range(48):
                pts, a, b, pitch, rows, *times, ok = map(int, line("frame", 13))
                require(pts == r * 48 + i and ok == 1, "timestamp or pixel mismatch")
                observe(a, b)
                actual.update((a, b))
                require(pitch >= 1920 and rows >= 1080, "invalid stride")
                if layout is None:
                    layout = (pitch, rows)
                require((pitch, rows) == layout, "layout changed during run")
                require(min(times) >= 0 and times[4] > 0, "invalid frame time")
                records.append(times)
            reports.append(dict(session=session, round=r, cores=sorted(actual),
                                **measure(records, used)))
            if r:
                samples.extend(records)
                cpu_ns += used
                cpus.update(actual)
        require(line("pool", 2) == ["20", "20"], "MPP pool still in use")
        prev, fds = counters("after", session)
        delta = tuple(y - x for x, y in zip(before, prev))
        require(delta[:2] == (240, 240) and delta[3:] == (0, 0), f"VDPU counters {delta}")
        require(0 <= delta[2] <= 240, f"invalid IRQ delta {delta[2]}")
        if delta[2] != 240:
            warnings.append(f"session {session} IRQ {delta[2]}/240, check polling fallback")
        # The first MPP context can open process-global descriptors.
        require(prev_fds is None or prev_fds == fds, "descriptor count changed after teardown")
        prev_fds = fds
        reports.append(dict(session=session, round="measured", cores=sorted(cpus),
                            **measure(samples, cpu_ns)))
    for i in range(12):
        n, a, b, ram, dma, begin, end = map(int, line("micro", 7))
        observe(a, b)
        require(n == i and min(ram, dma) > 0 and min(begin, end) >= 0, "invalid control copy")
        if i >= 2:
            micro.append((ram, dma, begin, end))
    require(not line("done", 0) and next(lines, None) is None, "extra samples")
    return dict(reports=reports, layout=layout, warnings=warnings, before=first, after=prev,
                micro=[median(c) / 1e6 for c in zip(*micro)])


def check_states(text, results):
    sections = text.split("stage=")
    require(len(sections) == 1 + 2 * len(CASES) and not sections[0], "incomplete run state")
    blocks = iter(sections[1:])
    previous, policies = None, []
    for (kind, core), result in results.items():
        result["frequencies"] = []
        for phase in ("before", "after"):
            label = f"{phase}-{kind}-{core}"
            lines = next(blocks).splitlines()
            require(len(lines) >= 13 and lines[0] == f"{label} policy=unchanged", label)
            for index, cpu in enumerate((0, 4)):
                policy, freq = lines[1 + 2 * index:3 + 2 * index]
                require(policy.startswith(f"cpu{cpu}.scaling_governor=")
                        and policy.split("=", 1)[1], f"{label}: governor")
                value = freq.removeprefix(f"cpu{cpu}.scaling_cur_freq=")
                require(value != freq and (value == "unavailable" or value.isdecimal()),
                        f"{label}: CPU frequency")
                policies.append(policy)
                result["frequencies"].append(value)
            # The optional /proc/meminfo precedes the eight VDPU fields.
            _, values = parse_snapshot("\n".join(lines[-8:]), label, require_health=True)
            require(values == result[phase], f"{label}: snapshot disagrees with session")
            if phase == "before" and previous is not None:
                require(previous == values, f"{label}: decoder active between cases")
            previous = values
    return policies


def manifest(path, names):
    files = {}
    for row in path.read_text(encoding="ascii").splitlines():
        digest, name = row.split("  ")
        require(len(digest) == 64 and all(c in "0123456789abcdef" for c in digest), "bad digest")
        require(name not in files, "duplicate digest")
        files[name] = digest
    require(files.keys() == names, "unexpected manifest members")
    return files


def load(folder, mode):
    logs = {f"{kind}-{core}.log" for kind, core in CASES}
    files = logs | {"state.txt", "inputs.json", "inputs.sha256", "binary.sha256"}
    for name, digest in manifest(folder / "results.sha256", files).items():
        require(hashlib.sha256((folder / name).read_bytes()).hexdigest() == digest, name)
    inputs = manifest(folder / "inputs.sha256",
                      {f"1080-{k}.{ext}" for k in ("ip", "idr") for ext in ("h264", "nv12")})
    binary = manifest(folder / "binary.sha256", {"output"})
    results = {}
    for k, c in CASES:
        name = folder / f"{k}-{c}.log"
        try:
            results[k, c] = parse(name.read_text(), mode, k, c)
        except ValueError as error:
            raise ValueError(f"{name}: {error}") from error
    policy = check_states((folder / "state.txt").read_text(), results)
    return (inputs, binary, policy), results


def compare(before, after, dest):
    old_meta, old = load(before, "baseline")
    new_meta, new = load(after, "cached")
    require(old_meta == new_meta, "inputs, executable or reported frequency policies differ")
    dest.mkdir(exist_ok=True, parents=True)
    warnings = []
    with (dest / "rounds.csv").open("w", newline="") as csv_file:
        writer = csv.DictWriter(csv_file, ["mode", "kind", "core", "session", "round", "cores", *METRICS])
        writer.writeheader()
        for mode, data in (("baseline", old), ("cached", new)):
            for (k, c), result in data.items():
                for row in result["reports"]:
                    writer.writerow(dict(mode=mode, kind=k, core=c, **row))
                warnings.extend(f"{mode} {k}/{c} {w}" for w in result["warnings"])
    summary = ["# ROCK 4D 紧密 NV12 输出", "",
               "每组报告 3 次会话的中位数，每次计入 192 帧。时间单位为毫秒每帧。",
               "普通内存和 DMA 对照使用相同的步幅。逐轮统计见 [rounds.csv](rounds.csv)。",
               "", "|码流|调度|版本|等待|复制|进程 CPU|总耗时|P95|fps|普通内存逐行复制|DMA 逐行复制|",
               "|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|"]
    details = ["", "## 核心、频率与设备计数", "",
               "核心来自每帧起止时的采样，频率为每组前后的读数（kHz）。"
               "unavailable 表示系统未提供读数。计数增量含预热帧。", "",
               "|码流|调度|版本|采样核心|CPU 0 前后|CPU 4 前后|提交|完成|中断|硬件错误|超时|",
               "|---|---|---|---|---|---|---:|---:|---:|---:|---:|"]
    for key in CASES:
        k, c = key
        require(old[key]["layout"] == new[key]["layout"], "stride differs between versions")
        runs = []
        for mode, result in (("baseline", old[key]), ("cached", new[key])):
            records = [row for row in result["reports"] if row["round"] == "measured"]
            runs.append(records)
            numbers = [median(r[name] for r in records) for name in ("wait", "copy", "cpu", "total", "p95", "fps")]
            numbers.extend(result["micro"][:2])
            summary.append(f"|{k}|{c}|{mode}|" + "|".join(f"{x:.3f}" for x in numbers) + "|")
            cores = sorted({cpu for row in records for cpu in row["cores"]})
            f0, f4, g0, g4 = result["frequencies"]
            delta = [str(b - a) for a, b in zip(result["before"], result["after"])]
            details.append(f"|{k}|{c}|{mode}|{cores}|{f0} / {g0}|{f4} / {g4}|" + "|".join(delta) + "|")
        for metric in ("copy", "cpu", "total", "p95"):
            wins = sum(b[metric] < a[metric] for a, b in zip(*runs))
            if metric in ("copy", "cpu") and wins < 3:
                warnings.append(f"{k}/{c} {metric} improved in {wins}/3 pairs")
            if metric in ("total", "p95") and median(b[metric] for b in runs[1]) > median(a[metric] for a in runs[0]):
                warnings.append(f"{k}/{c} higher median {metric}")
    summary += details + ["", "调频策略记录为 " + ", ".join(sorted(set(old_meta[2]))),
                          "", "## 检查结果", ""]
    summary += [f"- {w}" for w in warnings] or ["采集数据通过脚本检查。"]
    report = "\n".join(summary) + "\n"
    (dest / "comparison.md").write_text(report, encoding="utf-8")
    print(report)
    return 2 if warnings else 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("baseline", type=Path)
    parser.add_argument("cached", type=Path)
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    raise SystemExit(compare(args.baseline, args.cached, args.report))
