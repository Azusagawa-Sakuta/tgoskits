"""Audit a run on the host. No device interaction or inferred hardware windows."""
import argparse
import csv
from pathlib import Path


def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def overlap(a, b):
    """Total intersection of two ordered lists of disjoint half-open intervals."""
    i = j = total = 0
    while i < len(a) and j < len(b):
        start, end = a[i]
        left, right = b[j]
        total += max(0, min(end, right) - max(start, left))
        if end <= right:
            i += 1
        else:
            j += 1
    return total


def inspect(root, tag, model, mask, target, mode="run", reference=None):
    stats, runs, latency, memory, frames = {}, [], [], [], []
    meta = result = close = None
    first = last = submitted = hw_us = 0
    index = -2
    with (root / f"{tag}.log").open(encoding="utf-8") as log:
        for line in log:
            fields = line.split()
            if not fields:
                continue
            key, *data = fields
            if key == "META":
                meta = data
            elif key == "STATS":
                phase = data[0]
                check(phase not in stats and len(data) == 30, f"{tag} stats {phase}")
                stats[phase] = list(map(int, data[1:]))
            elif key == "MEM":
                memory.append(tuple(map(int, data)))
            elif key == "CLOSE":
                close = tuple(map(int, data))
            elif key == "END":
                result = list(map(int, data))
            elif key == "R":
                k, start, begin, finish, end, size, same, jobs, us = map(int, data)
                check(k == index and last <= start <= begin < finish <= end,
                      f"{tag} frame order/timing {index}")
                index += 1
                last = end
                check(size == (3588000 if model == "A" else 2002) and same == 1,
                      f"{tag} frame {k} differs from reference")
                check(jobs > 0 and 0 <= us * 1000 <= end - start, f"{tag} submit {k}")
                if reference is not None:
                    check(jobs == reference, f"{tag} incomplete submits at frame {k}")
                if k < 0:
                    continue
                if not k:
                    first = start
                latency.append(end - start)
                runs.append((begin, finish))
                if mode != "soak":
                    frames.append((start, end, jobs))
                submitted += jobs
                hw_us += us

    check(meta and meta[0] == tag and meta[2:] == [model, str(mask), str(target), mode],
          f"{tag} metadata")
    check("begin" in stats and "end" in stats, f"{tag} missing monitor samples")
    start, end = stats["begin"], stats["end"]
    delta = [b - a for a, b in zip(start, end)]
    busy = [delta[i] for i in (1, 3, 5, 7, 9)]
    print(f"{tag} driver_busy={sum(busy)} {busy} queued={delta[12]} "
          f"wait_ms={delta[13] / 1e6:.3f} hw_ms={hw_us / 1e3:.3f} "
          f"timeouts={delta[14]} faults={delta[22]} quarantined={end[15]}")
    check(all(n >= 0 for n in busy) and 0 <= delta[12] <= delta[4] and delta[13] >= 0,
          f"{tag} counter regression")
    check(not any(end[i] for i in (14, 15, 20, 21, 22)), f"{tag} device error")
    check(end[11] == mask and submitted == delta[10] == delta[17] > 0,
          f"{tag} driver mask or missing submit copy-back")
    check(delta[16] == delta[28] and delta[16] >= submitted, f"{tag} request count")
    count = len(runs)
    check(result == [0, 0, count] and count > 0 and hw_us > 0, f"{tag} incomplete run")
    check(len(memory) >= 2 and memory[0][0] <= first < last <= memory[-1][0],
          f"{tag} memory sample bounds")
    check(all(rss > 0 and avail >= 0 for _, rss, avail in memory), f"{tag} memory")
    if mode == "soak":
        check(memory[-1][0] - memory[0][0] >= target * 10**9,
              f"{tag} short soak")
        check(all(0 <= b[0] - a[0] <= 20 * 10**9 for a, b in zip(memory, memory[1:])),
              f"{tag} memory sample gap over 20 seconds")
    else:
        check(count == target, f"{tag} frame count")
    p95 = sorted(latency)[(95 * count - 1) // 100]
    print(f"{tag} matched={count}/{count} fps={count * 1e9 / (last-first):.3f} "
          f"p95_ms={p95 / 1e6:.3f} duration_s={(last-first) / 1e9:.3f} "
          f"rss_KiB(start,peak,end)={memory[0][1]},{max(m[1] for m in memory)},"
          f"{memory[-1][1]} min_available_KiB={min(m[2] for m in memory)}")
    if mode == "close":
        check(close and "close" in stats, "missing close observation")
        enter, left, right, leave, sampled, extra = close
        check(first <= enter <= left <= right <= leave < sampled <= last and not extra,
              "last close missed submit window or a later request interfered")
        check(stats["close"][8] > start[8], "missing GEM cleanup attempt")
    return runs, frames, close


def hardware(root, expected, close):
    """Require independent start/completion observations for device conclusions."""
    windows = {tag: [] for tag in expected}
    with (root / "hardware.csv").open(encoding="utf-8") as f:
        for row in csv.DictReader(f):
            tag = row["tag"]
            check(tag in expected, f"unexpected hardware tag {tag}")
            windows[tag].append(tuple(int(row[k]) for k in ("frame", "mask", "start_ns", "end_ns")))
    for tag, (mask, frames) in expected.items():
        jobs = windows[tag]
        offset = previous = 0
        for k, (start, end, n) in enumerate(frames):
            for frame, core, a, b in jobs[offset:offset + n]:
                check(frame == k and core == mask and max(start, previous) <= a < b <= end,
                      f"{tag} invalid hardware window {k}")
                previous = b
            offset += n
        check(len(jobs) == offset, f"{tag} incomplete hardware capture")
        windows[tag] = [(a, b) for _, _, a, b in jobs]
    for tag in ("same", "split"):
        ns = overlap(windows[tag + "a"], windows[tag + "b"])
        print(f"{tag} hardware_overlap_ms={ns / 1e6:.3f}")
        check(ns == 0 if tag == "same" else ns > 0, f"{tag} unexpected core overlap")
    _, left, right, _, sampled, _ = close
    start, end = windows["busy"][0]
    check(start <= left <= right < end, "last close missed hardware activity")
    with (root / "reclaim.csv").open(encoding="utf-8") as f:
        row, = csv.DictReader(f)
    refs, freed, requests, size = (int(row[k]) for k in
                                   ("refs_end_ns", "freed_ns", "later_requests", "dma_bytes"))
    check(row["state"] == "Operational" and size == 8 * 1024**2 and requests == 0
          and left <= refs <= freed <= sampled and end <= sampled,
          "busy GEM not reclaimed in the observed quiet interval")
    print("busy GEM reclaimed without a subsequent request")


def verify(root, require_hardware):
    evidence = root / "quarantine.csv"
    if evidence.exists():
        with evidence.open(encoding="utf-8") as f:
            for row in csv.DictReader(f):
                print(f"Quarantined {row['tag']} retained {int(row['dma_bytes'])} DMA bytes, "
                      "excluded from leak accounting")
        raise ValueError("quarantined run cannot establish normal device behavior")
    complete = root / "complete"
    if not complete.exists():
        for log in root.glob("*.log"):
            with log.open(encoding="utf-8", errors="replace") as f:
                for line in f:
                    if line.startswith(("STATS end ", "Quarantined", "FAIL ")):
                        print(log.name, line.strip())
        raise ValueError("incomplete run, inspect failing logs and driver state")
    seconds = int(complete.read_text(encoding="utf-8"))
    check(seconds > 0, "invalid soak duration")
    jobs = {}
    for name, model, core in (("refa", "A", 1), ("refb", "B", 2)):
        _, frames, _ = inspect(root, name, model, core, 1, "ref")
        jobs[model] = frames[0][2]
    for name, model, core, n in (("soloa", "A", 1, 40), ("solob1", "B", 1, 800),
                                 ("solob2", "B", 2, 800)):
        inspect(root, name, model, core, n, reference=jobs[model])
    expected = {}
    for tag, core in (("same", 1), ("split", 2), ("soak", 2)):
        mode = "soak" if tag == "soak" else "run"
        a, fa, _ = inspect(root, tag + "a", "A", 1, seconds if mode == "soak" else 40, mode, jobs["A"])
        b, fb, _ = inspect(root, tag + "b", "B", core, seconds if mode == "soak" else 800, mode, jobs["B"])
        ns = overlap(a, b)
        print(f"{tag} rknn_run_overlap_ms={ns / 1e6:.3f}")
        check(ns > 0, f"{tag} no overlapping calls")
        if mode == "run":
            expected[tag + "a"] = (1, fa)
            expected[tag + "b"] = (core, fb)
    log = (root / "lifetime.log").read_text(encoding="utf-8").splitlines()
    check([line.split()[1] for line in log if line.startswith("RECLAIM ")
           and line.endswith(" slots=1")] == ["exit", "sigkill", "last_fd"],
          "missing lifetime results")
    _, frames, close = inspect(root, "busy", "A", 1, 1, "close", jobs["A"])
    expected["busy"] = (1, frames)
    if require_hardware or (root / "hardware.csv").exists() or (root / "reclaim.csv").exists():
        hardware(root, expected, close)
    else:
        print("PENDING: hardware overlap and busy last-close reclamation need device traces")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--require-hardware", action="store_true")
    args = parser.parse_args()
    try:
        verify(args.root, args.require_hardware)
    except (ValueError, OSError, IndexError, KeyError) as exc:
        parser.exit(1, f"FAIL: {exc}\n")
