"""Convert the optional test kernel's measured events. Never infer missing times."""
import argparse
import csv
from pathlib import Path


def require(value, reason):
    if not value:
        raise ValueError(reason)


def rows(path):
    with path.open(encoding="ascii") as log:
        magic, version, count = log.readline().split()
        require((magic, version) == ("T07", "1") and 0 < int(count) <= 24576, path)
        records = []
        for i, line in enumerate(log):
            seq, *row = map(int, line.split())
            require(seq == i and len(row) == 6 and row[0] in (*range(1, 8), 9)
                    and min(row) >= 0, f"malformed record {path}:{i}")
            records.append(row)
        require(len(records) == int(count), f"truncated capture {path}")
        return records


def write(root, name, header, data):
    with (root / name).open("x", newline="", encoding="ascii") as f:
        writer = csv.writer(f)
        writer.writerow(header.split(","))
        writer.writerows(data)


def isolated(rows):
    """Return a lower bound for known direct allocations, excluding imports."""
    creates = {handle: size for k, _, handle, size, _, _ in rows if k == 3}
    rejected = {handle for k, _, handle, _, _, _ in rows if k == 6}
    if not rejected:
        return None
    # Only include page-aligned direct creates. The recorded request equals
    # allocated size for these entries on the 4 KiB test image. Field 3 of
    # event 6 is the entire charged pool, never a per-handle allocation.
    known = [creates[h] for h in rejected if h in creates and creates[h] % 4096 == 0]
    require(known, "Quarantined, no independently attributable retained bytes")
    require(not any(k == 5 and h in rejected for k, _, h, *_ in rows),
            "contradictory quarantine/free observations")
    return sum(known)


def frames(root, tag, events):
    lines = [line.split() for line in (root / f"{tag}.log").read_text().splitlines() if line]
    meta, = [line for line in lines if line[0] == "META"]
    require(meta[1] == tag, tag)
    pid, mask = int(meta[2]), int(meta[4])
    require(not any(ev[0] == 9 and ev[1] == pid for ev in events),
            f"{tag} failed, multi-core or multi-chunk submission")
    jobs = sorted((e for e in events if e[0] == 1 and e[1] == pid), key=lambda e: e[3])
    require(jobs, f"{tag} absent PID {pid}")
    out = []
    offset = 0
    previous = 0
    for line in lines:
        if line[0] != "R":
            continue
        k, left, _, _, right, _, same, n, _ = map(int, line[1:])
        require(n > 0 and same == 1 and offset + n <= len(jobs), f"{tag} missing jobs {k}")
        for _, _, core, start, pending, done in jobs[offset:offset+n]:
            require(core == mask and max(previous, left) <= start < done <= right,
                    f"{tag} core, clock domain or frame mismatch {k}")
            # Zero is emitted by the single-chunk driver when the first status
            # read already observes completion. There is no positive lower
            # bound for the duration in this case. Preserve the actual zero
            # and the completion timestamp, including the entire job count.
            require(pending == 0 or start < pending <= done,
                    f"{tag} invalid pending observation {k}")
            previous = done
            if k >= 0:
                out.append((tag, k, core, start, pending, done))
        offset += n
    require(out and offset == len(jobs), f"{tag} unmatched jobs")
    closes = [tuple(map(int, line[1:])) for line in lines if line[0] == "CLOSE"]
    return pid, out, closes


def reclaim(events, pid, first, close):
    enter, left, right, leave, sampled, extras = close
    require(enter <= first[3] <= left <= right < first[4] <= first[5] <= leave < sampled and not extras,
            "close missed first confirmed in-flight interval or additional ioctl observed")
    # Join the open-file destructor to its original global handle. An 8 MiB
    # allocation alone is ambiguous, e.g. the model may also own such a GEM.
    drops = [(t, h) for k, t, h, *_ in events if k == 7 and left <= t <= right]
    require(len(drops) == 1, "ambiguous card1 last-close observation")
    dropped, handle = drops[0]
    created, = [e for e in events if e[0] == 3 and e[2] == handle]
    require(created[1] < enter and created[4] == pid and created[3] == 8 * 1024**2,
            "probe GEM identity mismatch")
    refs, = [e for e in events if e[0] == 4 and e[2] == handle]
    freed, = [e for e in events if e[0] == 5 and e[2] == handle]
    require(refs[3] == freed[3] == created[3], "DMA backing size mismatch")
    require(dropped <= refs[1] <= freed[1] <= sampled, "release not observed before quiet interval ended")
    later = sum(k == 2 and left <= t <= sampled for k, t, *_ in events)
    require(later == 0, "ordinary card1 request during quiet interval")
    # #43 cannot remove a GEM after terminal quarantine. This is a direct
    # allocation with a recorded last close, destruction and completed drop.
    return ("Operational", refs[1], freed[1], later, freed[3])


def convert(root):
    names = ("hardware.csv", "reclaim.csv", "quarantine.csv")
    require(not any((root / n).exists() for n in names), "output already exists; use fresh logs")
    captures = {}
    for group in ("same", "split", "busy"):
        path = root / (group + ".raw")
        if path.exists():
            captures[group] = rows(path)
            retention = isolated(captures[group])
            if retention is not None:
                write(root, "quarantine.csv", "tag,dma_bytes", [(group, retention)])
                raise ValueError("Quarantined: known retained lower bound exported separately")
    require(len(captures) == 3, "missing one or more raw captures")
    hardware = []
    for group in ("same", "split", "busy"):
        events = captures[group]
        pids = set()
        for tag in (("busy",) if group == "busy" else (group+"a", group+"b")):
            pid, intervals, closes = frames(root, tag, events)
            require(pid not in pids, "overlapping runs cannot share a PID")
            pids.add(pid)
            hardware.extend(intervals)
            if tag == "busy":
                close, = closes
                result = reclaim(events, pid, intervals[0], close)
        require(all(e[1] in pids for e in events if e[0] in (1, 9)),
                "unrelated process submitted work")
    write(root, "hardware.csv", "tag,frame,mask,start_ns,end_ns,done_ns", hardware)
    write(root, "reclaim.csv", "state,refs_end_ns,freed_ns,later_requests,dma_bytes", [result])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    args = parser.parse_args()
    try:
        convert(args.root)
    except (ValueError, IndexError, OSError) as error:
        parser.exit(1, f"Unverified: {error}\n")
