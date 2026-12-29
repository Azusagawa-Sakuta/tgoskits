"""Replay the optional hold.patch case with the task 7 trace helpers."""
import argparse
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import convert
import verify

check = convert.require


def witness(rows, pid, jobs, close, mapped, unmapped):
    """Require the last close and mmap destruction in separate measured windows."""
    enter, left, right, leave, sampled, _ = close
    first = jobs[0]
    _, refs, freed, later, size = convert.reclaim(rows, pid, first, close)
    begin, allocated, map_start, map_done, local, offset, requested = mapped
    held, unmap_start, unmap_end, head, tail = unmapped
    check(0 < begin < allocated <= map_start < map_done < enter, "map setup order")
    check(local > 0 and offset == local << 12 and requested == size, "map selector or size")
    check(head == 0x484f4c44 and tail == head ^ 0xffffffff, "marker readback")
    check(leave + 95_000_000 <= held <= unmap_start <= refs <= freed <= unmap_end
          and unmap_end + 950_000_000 <= sampled, "missing retention or release outside munmap")
    # There is one independent fd, one direct allocation and no exported fd.
    # Its fd-local selector must not be mistaken for a global GEM handle.
    created, = [e for e in rows if e[0] == 3 and begin <= e[1] <= allocated]
    drop, = [e for e in rows if e[0] == 7 and left <= e[1] <= right]
    handle = created[2]
    check(handle > 0 and handle == drop[2] and created[4] == pid, "wrong probe")
    check([e[0] for e in rows if e[0] in (3, 7, 4, 5) and e[2] == handle] == [3, 7, 4, 5],
          "ambiguous lifetime")
    check(any(e[0] == 2 and map_start <= e[1] <= map_done for e in rows),
          "no device mapping event")
    check(all(e[0] not in (1, 9) or e[1] == pid for e in rows), "unrelated work")
    check(len(jobs) > 1 and sampled < jobs[1][3], "next submission already started")
    check(not any(e[0] == 1 and e[3] != first[3] and e[3] <= sampled and e[5] >= left
                  for e in rows), "unrelated in-flight work")
    print(f"pid={pid} global={handle} local={local} bytes={size} later_requests={later}")
    print(f"start={first[3]} close={left}..{right} drop={drop[1]} "
          f"pending={first[4]} done={first[5]} returned={leave}")
    print(f"readback={held} munmap={unmap_start}..{unmap_end} "
          f"last_ref={refs} dma_dropped={freed} sampled={sampled} next={jobs[1][3]}")
    print(f"hold_after_completion_ms={(held-first[5])/1e6:.6f} "
          f"quiet_after_free_ms={(sampled-freed)/1e6:.6f}")
    return handle


def replay(root):
    rows = convert.rows(root / "hold.raw")
    retained = convert.isolated(rows)
    check(retained is None, f"Quarantined: known retained lower bound {retained} bytes")
    _, ref, _ = verify.inspect(root, "refa", "A", 1, 1, "ref")
    _, _, close = verify.inspect(root, "hold", "A", 1, 1, "close", ref[0][2])
    content = (root / "hold.log").read_text(encoding="utf-8").splitlines()
    def event(name):
        line, = [line for line in content if line.startswith(name + " ")]
        return tuple(map(int, line.split()[1:]))
    pid, jobs, closes = convert.frames(root, "hold", rows)
    check(closes == [close], "missing close or duplicate")
    handle = witness(rows, pid, jobs, close, event("MAPPED"), event("UNMAPPED"))
    print("Selected raw events:")
    for seq, e in enumerate(rows):
        if (e[0] in (3, 4, 5, 7) and e[2] == handle) or (e[0] == 1 and e[3] == jobs[0][3]):
            print(seq, *e)
    print("PASS last close while hardware pending; mapping held past completion; "
          "DMA destructor returned during munmap without further ordinary requests")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("root", type=Path)
    try:
        replay(p.parse_args().root)
    except (ValueError, OSError, IndexError) as e:
        p.exit(1, f"Unverified: {e}\n")
