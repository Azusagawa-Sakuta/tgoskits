"""Validate board snapshots against the two counter deltas in each hardware log."""

from compare import require

COUNTERS = ("submitted", "completed", "irq_handled", "hw_errors", "timeouts")
BASE = {"available", *COUNTERS}
HEALTH = {"faulted", "retained_dma"}


def parse_snapshot(text, path, require_health=False):
    fields = {}
    for line in text.splitlines():
        key, sep, value = line.partition(": ")
        require(key and sep and key not in fields, f"{path}: invalid or duplicate field {key}")
        fields[key] = value
    has_health = fields.keys() == BASE | HEALTH
    require(has_health or fields.keys() == BASE, f"{path}: incompatible /proc/vdpu383")
    require(has_health or not require_health, f"{path}: missing VDPU383 health fields")
    require(fields["available"] == "true", f"{path}: VDPU383 unavailable")

    def number(key):
        value = fields[key]
        require(value.isascii() and value.isdecimal() and int(value) < 2**63,
                f"{path}: invalid {key}")
        return int(value)

    if has_health:
        require(fields["faulted"] == "false", f"{path}: VDPU383 faulted")
        require(number("retained_dma") == 0, f"{path}: VDPU383 retained DMA buffers")
    return has_health, tuple(number(key) for key in COUNTERS)


def check_snapshots(read, cases, require_health=False):
    """Read paths relative to the result root, in run9.sh execution order."""
    health, first = parse_snapshot(read("before"), "before", require_health)

    def snapshot(path):
        present, values = parse_snapshot(read(path), path)
        require(present == health, f"{path}: VDPU383 schema changed during test")
        return values

    previous = first
    for case in cases:
        before = snapshot(f"{case}/before")
        after = snapshot(f"{case}/after")
        require(previous == before, f"{case}: board activity between runs")
        rows = [line.split() for line in read(f"{case}/hw.log").splitlines()
                if line.startswith("COUNTERS ")]
        require(len(rows) == 2, f"{case}: expected two counter records")
        for row, phase, count in zip(rows, ("warmup", "measured"), (4, 24)):
            require(len(row) == 7 and row[1] == phase, f"{case}: invalid {phase} counters")
            submitted, completed, irq, errors, timeouts = map(int, row[2:])
            require(submitted == completed == count and 0 <= irq <= count
                    and errors == timeouts == 0, f"{case}: inconsistent {phase} counters")
        logged = tuple(sum(map(int, values)) for values in zip(rows[0][2:], rows[1][2:]))
        changes = tuple(end - start for start, end in zip(before, after))
        require(changes == logged, f"{case}: board delta differs from phase logs")
        previous = after
    require(previous == snapshot("after"), "unaccounted hardware activity after final run")
    return health, {key: end - start for key, start, end in zip(COUNTERS, first, previous)}
