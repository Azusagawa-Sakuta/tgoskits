# Workload template versions and legacy #70 records

The workload/transport template changed during PR #72, so records produced by
the old #70 release package cannot be re-audited with the current verifier.
They are kept as historical records and are not mixed with the final results.

## Final template (current, TEMPLATE_VERSION = 2)

- `workload.py` (branch): `03a09bbcbe7e6c038a888b9203e2786787a2dfe72e6930a53170e61bffc94762`;
  the image copy is semantically identical (`23f88ae5…`, only trailing newline difference).
- `bench.py` (after 897c77b): `94d51feda9669711f08b797e15ccf5c802b1dd1b72994c52e89e6186dd85470a`
- `verify.py` (with template_version check): byte hash changes in the review-fix commit.
- Template changes vs old #70 release: mixed camera rate 30→30.05 Hz,
  UDP `receiveBufferSize` 212992→4194304 / `maxMessageSize` 16384→65000,
  SHM `segment_size` 16→64 MiB, mixed default history depth 32 (set by `bench.py`).
- New manifests include `"template_version": 2` (from `workload.TEMPLATE_VERSION`);
  `verify.py` rejects mismatched versions explicitly
  (`workload template version X != 2`). Manifests written before this field
  existed are accepted only when their archived profile matches the current
  template exactly; old #70 profiles are reported distinctly as
  `legacy workload template record; cannot revalidate with current template`.

## Old #70 release records (historical baseline only)

Archive: `validation/issue70-release/robot-bench-rock4d-retest.zip`
(sha256 `38d56573b1a320b28984e2dfcbb6b013866af9657640d9824b00fef8448e8563`).
Old arm64 package: `robot-bench-humble-arm64.tar.xz`
(sha256 `bb3744e8e7c1a51b2d4226bfcf788799ca61152ffbc2f819262f814090622000`).

Old package script hashes (`old-release-SHA256SUMS`):
`workload.py 73e33f47…`, `bench.py c84b2fd2…`, `verify.py 7668556a…`,
`robot-worker 71a45f0b…`, `robot-bench 78f641ab…`.

The retest zip contains 11 summaries: **10 PASS + 1 FAIL (mixed)**.

| old PASS record | mode | transport |
|---|---|---|
| compose | concurrent | udp |
| many | ipc | udp |
| mixshm | concurrent | shm |
| recover | recovery | udp |
| restart | restart | udp |
| shm | ipc | shm |
| shm10 | soak | shm |
| soak5 | soak | udp |
| udp | ipc | udp |
| udp10 | soak | udp |

The 10 old PASS records use the old template profile (UDP transport SHA-256
`4300856c…` for the common cases, SHM `0228645b…`, udp10 `6868e132…`); they were
verified by the old `verify.py` and are **not** re-validated by the new
verifier. The old mixed record FAILed; the report's quiet baseline is separate
and is archived with its raw logs in
`validation/ros2-udp-baseline-quiet-9sent0recv/`.

## Final results use the new template

The existing final validation records (`validation/ros2-udp-starry-final/`,
`validation/ros2-udp-linux-final2/`, etc.) were produced with this same final
template before the explicit `template_version` field was added; their archived
profiles match the current template, so the updated verifier accepts them via
the legacy-profile path. Runs made after this change record
`"template_version": 2` in `manifest.json`. `matrix.py` now prints
`log=` on each case result (and `FAILED <case> log=...` on failure) so the
preserved console log location is visible without opening `matrix.json`.
