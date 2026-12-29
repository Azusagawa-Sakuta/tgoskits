# PR #72 review follow-up — pushed, board-validated

Reviewer comment: https://github.com/MF-B/tgoskits/pull/72#issuecomment-8171654582
(2026-12-29). Changes were pushed to the PR branch (after merging the new base
`rk3576/integration` at `07d35f6b`; PR head `e9dedea2`); validation evidence was
pushed to `evidence/pr72-issue70` at `a46a71a4`. The review comment is on hold
per user instruction; PR body has not been updated. Physical Ethernet (item 1)
is deferred.

Local worktree: `/root/tgoskits-feat-format`
Current HEAD: `e9dedea2` on `feat/ros2-udp-loopback-performance`; remote PR head
is also `e9dedea2` (PR mergeable after resolving `tcp.rs` conflict).

- `bdc232e` net: stage UDP sends before commit and keep loopback bindings stable
- `c95dceb` bench: harden SHM ownership, pre-window warmup and entrypoints
- `c840797` bench: report absent resource observations as null
- `26efa64` bench: mark matrix.py executable (mode 100755; core.filemode=false
  had dropped the mode after an earlier index reset)
- `1c48788` docs: record review-fix 30-minute long run
- `e9dedea2` merge `origin/rk3576/integration` (`07d35f6b`); resolved
  `tcp.rs` conflict by keeping base's `connected_tcp_pair`/`TCP_PAIR_LOCK` and
  adding `HOST_SOCKET_TEST_LOCK` to the four TCP pair tests
- `a46a71a4` evidence branch: archive PR #72 review-fix validation

Board validation was done afterwards with the new review kernel
`8afc22c1…` (SD FAT) and worker `7bdc8c22…`; see
`validation/ros2-udp-review-20261229/README.md`. A final-version same-condition
30 min mixed-UDP run was also completed on 2026-12-30: **PASS, verify rc0,
camera 54074/54074 = 30.041 Hz, all links 0 loss**.

## Item 1 — physical Ethernet (DEFERRED, unchanged)

Not addressed, per user instruction ("物理网口可以先等一等"). Still open:
production MTU 65535 / DF inability to fragment / TCP MSS at egress and
regression tests using the production configuration. No Ethernet-related file
was changed in these two local commits.

## Item 2 — UDP send semantics (done)

Files: `net/ax-net/src/udp.rs`, `wrapper.rs`, `tcp.rs`, `lib.rs`,
`udp/rcvbuf_tests.rs`, new `udp/send_tests.rs`.

- `try_send` stages the **entire** payload before committing:
  - normal and cork-flush paths read into a local buffer first (cork prefix
    copied from pending state); `MSG_MORE` uses `read_exact` before creating or
    extending cork.
  - any read error is returned through the original `IoError` (`NetError::Io`);
    short/EOF uses `UnexpectedEof`; no assert, no residual TX/RX data, no
    receiver wake, no `request_poll`, no cork change on failure.
  - only a successful commit clears cork; return values preserved (normal =
    payload bytes; cork flush = bytes consumed from current user buffer;
    zero-length datagrams preserved).
- Loopback delivery uses new `SocketSetWrapper::with_unique_udp_loopback`:
  holds `udp_binds` from lookup through `inner` and the enqueue; `remove` uses
  the same `udp_binds -> inner` order. Removed the separate lookup / delivery
  lock gap (`udp_loopback_target` etc.).
- Fast path now always sets
  `packet_meta_for_traffic_class(ReceivedTrafficClass::Ipv4(tos))`, including
  `tos == 0`, so `IP_RECVTOS` still emits a zero-valued cmsg.
- 10 new host tests (`udp/send_tests.rs`): loopback/normal read error and short
  read, cork/MSG_MORE error, TOS 0 and non-zero cmsg, close/rebind routing,
  rebind during read, zero-length datagrams. Wrapper tests add lock-hold and
  threaded rebind-while-delivering regression. A `HOST_SOCKET_TEST_LOCK`
  serializes existing tests that poll the global socket set (occasional
  cross-test TX interference).
- Tests: `cargo test -p ax-net --features host-test` → **191 passed, 0 failed**
  plus `tests/std.rs` 3 passed; repeated send_tests/wrapper::tests ×10; fmt
  clean. No vendored smoltcp change. Trade-off: one heap staging buffer + copy
  per send; noted as a possible future per-socket scratch optimization.

## Item 3 — SHM ownership, fast-exit scope, observations (done, board validated)

Files: `bench.py`, `worker.cpp`, `test_bench.py`, `smoke.sh`, `README.md`.

- Replaced global filename diff with identity snapshots
  (`dev/ino/mtime`), failure = `ok=False` (never an empty baseline).
- Round probes worker `/proc/<pid>/maps` (including `(deleted)`) and fds to
  record object → round PID + inode ownership evidence. Cleanup only removes a
  new name when: pre+post snapshots ok; not reusing a pre name/inode; observed
  mapped/opened by a round worker; complete live `/proc` scan has no remaining
  user; inode rechecked before unlink. Otherwise kept with reason; global
  uncertainty skips all (`skipped`).
- `processes.json` `cleanup.shm` records pre/post (with identities), new,
  reused, observed, live_scan (processes/references counts), live_users, owned,
  removed, kept reasons, skipped; console adds `SHM_STATE`/`SHM_UNRESOLVED`.
- Starry fast exit is now opt-in `--starry-fast-exit`, effective only on
  StarryOS release 10.0.0; default and all Linux runs take normal teardown and
  `rclcpp::shutdown()`. `smoke.sh` passes it **only for split20**.
- `resources.jsonl` adds `shm_maps`, `mmap_regions`, `futex_waiters` (null when
  unobservable); `processes.json` `shutdown` holds per-observation and peak
  mmap/futex data. On Starry, active-worker rows have `futex_waiters=null`
  (task wchan/syscall not observable); `c840797` also makes empty before/after
  rows `null` instead of summing an empty set to 0, so peaks stay null. A
  Starry incomplete `/proc` scan makes cleanup skip.
- 42 Python tests pass (see below), including snapshot failure, incomplete
  scan, reuse/name/inode, identity mismatch, foreign observer, unlink recheck,
  mmap/futex parsing, warmup/fast-exit policy, normal-exit/warmup fields.
- **Board validation (2026-12-29)**: new worker `7bdc8c22…` deployed to
  `/root/robot-bench-review/`. Full `smoke.sh --stress` 13/13 PASS (only split20
  uses fast-exit; soak10/recovery10 and all normal cases exit gracefully);
  `cleanup.shm` pre/post ok, new0 removed0, SHM after0. Full matrix 14/14 PASS.
  A controlled IPC SHM run with explicit `--starry-fast-exit` left 19 new
  objects: ownership cleanup removed the 14 objects with observed round-worker
  map/fd evidence, kept the five `sem.fastrtps_*_mutex` files as `not-observed`
  and printed `SHM_UNRESOLVED`; they were confirmed as created by that run and
  manually removed (`/dev/shm` back to 0). This is the intended "uncertain ->
  skip" behavior.
- Strict ownership scan requires all live processes' maps+fds readable; on
  Starry if incomplete it skips and reports `SHM_UNRESOLVED` (safe default).
  Same-domain concurrent DDS processes remain a theoretical risk; use separate
  `--domain` or serialize.

## Item 4 — rate/loss, window vs drain, warmup (done; cold/warm and 30 min final board validated)

- Warmup moved out of the measurement window: after discovery is complete and
  before `ready`, every publisher stage (sources and relays) sends one `seq=0`
  frame from its own buffer; receiver ignores it for stats. It no longer
  increments `sent`/`first_ns`/`last_ns` and never occupies window time.
- `--warmup auto|on|off` (alias `--warmup-mode`): auto = Linux best_effort,
  Starry always gated off, `off` = cold start; `on`+reliable errors. Manifest
  records `warmup_mode`/`warmup_enabled`; worker `end` records `warmup`,
  per-node `warm_sent`/`warm_ns`, per-input `warm_received`. Cold/warm runs can
  now be saved separately (README example).
- Exact window/drain analysis in `ros2-udp-rate-and-drain-final.md`:
  final matrix mixed-udp (fastpath6, worker 09fab3d0) sent 89, received 89;
  last receive is **+10.698578 ms after window end**; summary's 89/3 s =
  29.667 Hz is a 3 s window-boundary quantized number (88 in-window + 1 drain),
  while 30.05 Hz is the target chosen to offset 30.00 Hz timer quantization
  (1799/1800 = 29.983 Hz over 30 min).
- The 30 min 30.041/30.049 Hz records use **fastpath5 (dcb6945c) + old worker
  (71a45f0b)**, not the pre-review final fastpath6/worker 09fab3d0. The
  pre-review artifact remains 3 s only; its long-run claims are scoped
  accordingly in README/analysis note.
- **Linux best_effort board result (new worker)**: cold start (`--warmup off`)
  30 sent / 29 received (lost 1, 3.333%); warm (`--warmup on`) 30/30, 0 loss,
  `warm_sent=1`, `warm_ns = window.start − 171.6 ms`, i.e. warmup is before the
  window, not an uncounted in-window frame. `warm_received=0` means the seq=0
  frame itself was absorbed by the first-write race; all measured frames then
  arrived. Linux full matrix 14/14 PASS with new worker/code.
- **Final-version 30 min same-condition board result (2026-12-30)**: review
  kernel `8afc22c1…` + worker `7bdc8c22…` + bench `9c022aed…`; 5-process
  mixed UDP, duration 1800, depth 32, interval 2, spool `/tmp`, worker CPU0–6,
  strict 0. **PASS, exit0, `verify` rc0**: camera 54074/54074 = **30.041 Hz**,
  all nine links 0 loss/gaps0; mean 21.904 ms, p95 28.863 ms, p99 31.455 ms,
  max 140.719 ms; last receive +14.537 ms after window end (drain); peak RSS
  179,452 KiB, threads45/fds60/sockets25, SHM0. Evidence:
  `validation/ros2-udp-review-20261229/long30/`.
- `summary.json`/verify loss semantics unchanged; warm counts remain in worker
  `end` logs and manifest.

## Item 5 — reproduction entrypoints, template version, baseline (done)

- `matrix.py` is executable (git mode 100755); `CMakeLists.txt` installs it
  with `install(PROGRAMS robot-bench smoke.sh matrix.py)`.
- `--dry-run` without `--output` uses `<output>` placeholder (no TypeError);
  tests added.
- `matrix.py` prints `log=<console>` on every RESULT and `FAILED <case>
  log=...` on failure; logs are preserved. `smoke.sh` failure prints
  `FAIL <case> log=<file>`.
- `workload.TEMPLATE_VERSION = 2`; new manifests include `template_version`,
  kernel/warmup/fast-exit fields. `verify.py` checks version; legacy manifests
  without the field are accepted only if their archived profile equals the
  current template, otherwise reported distinctly as
  `legacy workload template record; cannot revalidate with current template`.
  Checked: a current final record still `VERIFIED`; old #70 `many` record now
  reports the legacy message.
- Legacy #70 10 PASS records (old retest zip; old template/profile hashes) are
  documented separately in `ros2-udp-template-versions.md`; they are not
  revalidated by the current verifier.
- `ros2-udp-baseline-quiet-9sent0recv/` adds the missing 9-sent/0-received
  baseline: raw quiet run copied verbatim, `summarize.py` deriving
  `derived-summary.json` from worker end logs (`camera_sent: 9`,
  `vision_camera_received: 0`), old-release script hashes, run identity and
  explanation that no supervisor `summary.json` existed.

## Tests actually run (2026-12-29, local WSL)

| what | result |
|---|---|
| `cargo test -p ax-net --features host-test` (before base merge) | **191 passed + 3 std; 0 failed**; doctests 2 ignored (pre-existing) |
| `cargo test -p ax-net --features host-test` (after merging base `07d35f6b`) | **195 passed + 3 std; 0 failed** |
| `python3 -B -m unittest discover` (robot-bench) | **42 tests OK** |
| `cargo fmt --check -p ax-net`; `git diff --check` | pass |
| `sh -n smoke.sh`; worker stub `g++ -fsyntax-only` (agent) | pass |
| real ROS 2 Humble arm64 cross-build (`aarch64-linux-gnu-g++-11` + SDK) | pass; `robot-worker` SHA-256 `7bdc8c2210483e8ef2f1b2af9166aa6de3e93952acad88b271dcc055b9795185` (818152 B) |
| Starry board: new kernel + worker, `smoke.sh --stress` | **13/13 PASS**, exit0, SHM after0 |
| Starry board: full strict-zero matrix (CPU 0–6) | **14/14 PASS**, failures0 |
| Starry board: default smoke recheck | **9/9 PASS**, exit0 (first attempt 8/9 due one transient split imu loss; 3 reruns + stress passed) |
| Starry board: controlled SHM + `--starry-fast-exit` cleanup | removed 14 owned; kept 5 `not-observed` semaphores + `SHM_UNRESOLVED`; after manual confirmation removed, SHM0 |
| Linux board: full strict-zero matrix (no affinity) | **14/14 PASS**, failures0 |
| Linux board: best_effort cold vs warm | **30/29 lost1** vs **30/30 lost0**; warm frame 171.6 ms before window |
| Starry post-fix observation recheck | before/after `null`, active futex `null`, peaks null; bench.py `9c022aed…`; SHM0 |
| final-version 30 min mixed-UDP long run (same condition) | **PASS**, verify rc0, camera **54074/54074 = 30.041 Hz**, all links 0 loss |

## Open / next (after user review)

1. Physical Ethernet review item 1 (MTU/DF/MSS/tests) — intentionally deferred.
2. Review comment is on hold (user instruction); PR body not updated yet.

## Board evidence

Full board evidence, commands, hashes and caveats:
`validation/ros2-udp-review-20261229/README.md`.
