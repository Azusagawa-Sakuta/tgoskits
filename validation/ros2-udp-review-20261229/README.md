# PR #72 review-fix board validation (2026-12-29)

Board validation of the local review-fix commits on top of PR head `897c77b`:

- commits pushed to the PR branch: `bdc232e` (net UDP semantics), `c95dceb`
  (bench/SHM/warmup/entrypoints/template), `c840797` (empty resource
  observations -> null), `26efa64` (matrix.py git mode 100755), `1c48788`
  (README: final-version 30 min result); after merging base `rk3576/integration`
  (`07d35f6b`) the PR head is `e9dedea2` (mergeable; `tcp.rs` conflict resolved)
- evidence branch `evidence/pr72-issue70` updated at `a46a71a4`
- ROCK 4D / RK3576, StarryOS 10.0.0 and the same board's Linux 6.1.84
- **new review kernel**: `artifacts/starryos-review.bin`, SHA-256
  `8afc22c141d3d47845b619ad5205b011ddc35e97d5dfeda7012a8da5afa610c8` (12,763,136 B)
  - written to the SD FAT boot partition `E:\starryos.bin` (U-Boot loads
    `fatload mmc 1:1 ... starryos.bin`); boot log captured 12,763,136 bytes read
    (`logs/boot-review-starry.txt`)
  - **the rootfs copy `/boot/starryos.bin` was left unchanged** (it is not what
    U-Boot boots; the old fastpath6 copy remains there; do not confuse it with
    the running kernel)
  - old fastpath6 kernel backed up at `artifacts/starryos.fastpath6-board-backup.bin`
- **new worker**: SHA-256
  `7bdc8c2210483e8ef2f1b2af9166aa6de3e93952acad88b271dcc055b9795185`
  (cross-built with the real ROS 2 Humble arm64 SDK)
- bench package hashes at main validation: `bench.py 70f71cc8…`,
  `matrix.py 7b17d112…`, `verify.py 7186ed0c…`, `workload.py f500218a…`;
  all manifests have `template_version: 2`. After the main runs, the small
  empty-observation null fix was applied (`c840797`): **current** `bench.py` is
  `9c022aed…`, worker unchanged; a follow-up obs check confirmed before/after
  rows are now `null` and peak_futex is `null` on Starry. See below.
- new package uploaded over serial to `/root/robot-bench-review/`; old
  `/root/robot-bench-run/` was left untouched

## Results

| test | result | evidence |
|---|---|---|
| Starry `smoke.sh --stress` (13 cases) | **13/13 PASS**, exit0, SHM after 0 | `starry/review-stress/`, `logs/run-review-stress.txt` |
| Starry full strict-zero matrix (14 cases, CPU 0–6) | **14/14 PASS**, failures0, SHM after 0 | `starry/review-matrix/`, `logs/run-review-matrix.txt` |
| Starry default `smoke.sh` (9 cases), recheck | **9/9 PASS**, exit0 | `extra/review-smoke-recheck/`, `logs/run-review-smoke-recheck.txt` |
| Starry default smoke, first attempt | 8/9; `split` imu→estimate lost **1/144** (single transient); 3 standalone `split` reruns + stress all PASS | `starry/review-smoke/`, `logs/run-review-smoke2.txt`, `logs/run-review-split3.txt` |
| Linux full strict-zero matrix (14 cases, no affinity) | **14/14 PASS**, failures0 | `linux/review-linux-matrix/`, `logs/run-review-linux-matrix.txt` |
| Linux best_effort cold start (`--warmup off`) | 30 sent / **29 recv, lost 1 (3.333%)**; first measured frame lost | `linux/review-linux-best-cold/` |
| Linux best_effort warm (`--warmup on`) | 30 sent / **30 recv, 0 loss**; `warm_sent=1`, `warm_ns = window.start − 171.6 ms`; `warm_received=0` (the seq=0 warm frame itself was absorbed by the first-write race; measured frames all arrived) | `linux/review-linux-best-warm/` |
| SHM + explicit `--starry-fast-exit` diagnostic (IPC 1K/10Hz/shm) | 19 new SHM objects; **removed 14** confirmed-owned segments/ports; **kept 5** `sem.fastrtps_*_mutex` as `not-observed` + printed `SHM_UNRESOLVED`; after manual confirmation+remove `/dev/shm`=0 | `extra/review-shm-fast-exit/`, `logs/run-review-shm-fast-exit.txt`, `logs/run-review-cleanup-sems.txt` |
| Normal Starry teardown (non-split20, incl. soak10/recovery10) | all 13 stress cases PASS with only split20 opting into fast-exit; normal SHM cases end with `pre/post ok, new=0 removed=0 skipped=None`, SHM after0 | `starry/review-stress/` |
| CLI entries | `./matrix.py --list` → 14; `./matrix.py --sweep mixed --dry-run` → 2 commands without `--output`; matrix result prints `log=` | `logs/run-review-cleanup-sems.txt`, matrix logs |
| Post-fix observation recheck (Starry, IPC SHM) | before/after `shm_maps/mmap_regions/futex_waiters` all `null`; active rows mmap/shm observed, futex `null`; cleanup new0 removed0 skippedNone; `bench.py=9c022aed…` | `logs/run-review-obs-check.txt`, board `/root/review-obs-check` |
| **Final-version 30 min mixed UDP** (same condition as fastpath5 30 min; 5 proc, depth32, interval2, spool `/tmp`, CPU0–6) | **PASS, exit0, verify rc0**: camera **54074/54074 = 30.041 Hz**, 9 links 0 lost/gaps0; mean21.904ms p95 28.863 p99 31.455 max140.719; last RX +14.537ms after window end; peak RSS179452KiB, threads45/fds60/sockets25; SHM0 | `long30/review-mixed-30m/`, `logs/run-review-30m-report.txt`, `logs/monitor-review-30m.txt` |

The first default smoke's one-frame loss was not reproduced in three direct
`split` reruns or in the 13-case stress / 14-case matrix; the recheck default
smoke is clean 9/9. The failing attempt directory is kept for transparency.

The main board runs above used `bench.py 70f71cc8…`. The later `c840797` fix
only changes the aggregation of an empty worker row from `0` to `null` (and
the corresponding test); it does not alter pass/fail or rate/loss logic.
`bench.py 9c022aed…` was uploaded and a targeted IPC-SHM run verified the new
null semantics (`logs/run-review-obs-check.txt`); full matrix/stress were not
re-run after this minor observation-only change.

## What the controlled SHM fast-exit run shows

Normal Starry/Linux runs gracefully tear down Fast DDS and left no new SHM
objects. To exercise ownership cleanup, an explicit `--starry-fast-exit` IPC
SHM diagnostic was run (19 new names in post snapshot, pre count 0):

- `CLEANED_SHM` removed 14 objects with observed round-worker maps/fd evidence.
- Five `sem.fastrtps_port*_mutex` files had **no ownership evidence**
  (`not-observed`), were not deleted, and were listed by `SHM_UNRESOLVED`.
- Since pre snapshot was 0 and these names were created only by that diagnostic,
  they were then manually confirmed and removed; `/dev/shm` returned to 0.
- This is the intended conservative behavior: name-diff alone never deletes an
  object; missing evidence -> keep and report.

## Commands

```sh
# Starry
export ROBOT_ROS_PREFIX=/opt/ros2-loopback
cd /root/robot-bench-review
./smoke.sh /root/review-smoke-recheck
./smoke.sh --stress /root/review-stress
export ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6
./matrix.py --output /root/review-matrix --duration 3 --ready-timeout 23 --allow-failures

# Linux (U-Boot: boot_android mmc 1; ext4load .../linux-6.1.84 -> 0x60200000;
# ext4load .../linux-rock-4d-spi.dtb -> 0x70000000; booti; init=/boot/linux-sh)
mount -t proc proc /proc; mount -t sysfs sysfs /sys
mkdir -p /dev/shm; mount -t tmpfs tmpfs /dev/shm
/sbin/ip addr add 127.0.0.1/8 dev lo; /sbin/ip link set lo up
cd /root/robot-bench-review
export ROBOT_ROS_PREFIX=/opt/ros2-loopback; unset ROBOT_BENCH_WORKER_CPUS
./robot-bench --mode ipc --size 1M --rate 10 --qos best_effort --duration 3 \
  --warmup off --max-loss-pct 100 --output /root/review-linux-best-cold
./robot-bench --mode ipc --size 1M --rate 10 --qos best_effort --duration 3 \
  --warmup on --output /root/review-linux-best-warm
./matrix.py --output /root/review-linux-matrix --duration 3 --ready-timeout 23 \
  --timeout 90 --allow-failures
```

Linux setup/probe details are in `logs/linux-review-setup.txt`,
`logs/run-review-linux-best-effort.txt`, and `logs/probe-review-linux-warm.txt`.

Final-version 30 min long run (same condition as fastpath5 long record; start
2026-12-29 23:48:27 local, completed 2026-12-30; 1800 s window):

```sh
export ROBOT_ROS_PREFIX=/opt/ros2-loopback
export ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6
cd /root/robot-bench-review
./robot-bench --mode concurrent --workload mixed --processes 5 --transport udp \
  --duration 1800 --ready-timeout 23 --interval 2 --spool-dir /tmp \
  --output /root/review-mixed-30m
./robot-bench verify /root/review-mixed-30m
```

## Archives (SHA-256 verified)

| archive | sha256 |
|---|---|
| `archives/review-evidence.tar.gz` (Starry stress/matrix/smoke) | `cbca37d078bf713b1e127036e77dd741513f931120c288eebd347d99e31cafc4` |
| `archives/review-linux-evidence.tar.gz` (Linux matrix + cold/warm) | `ddd66fdacdd237b178ccf7a99ad7c1dd5bbd44c07befc12ccabe88828d091d82` |
| `archives/review-extra-evidence.tar.gz` (SHM fast-exit diagnostic) | `56a6a4d19ea4403d7b4b557e3758de197a9b30b2ad94b365c2ad4275b30679f8` |
| `archives/review-smoke-recheck.tar.gz` (clean 9/9) | `de9c0796eab156d2861ce3b48d17ec9b4e954ce180ae1e3315cef9fa96816fac` |
| `archives/review-mixed-30m-compact.tar.gz` (30 min key evidence: manifest/summary/transport/processes/resources/end-events/logs/verify) | `cdddbb4e4d33962dc5a1450bd52f9f175425be93d70aeb41b29809aec2f20448` |

For the 30 min run, full worker logs remain on the board under
`/root/review-mixed-30m` (full archive `/root/review-mixed-30m-evidence.tar.gz`,
590,809 B, SHA-256 `41766bc9cfea98958c1eb9cf9b06b70cc27717d2a1bc5693478ef1f085878ba3`);
the local compact archive keeps all summary/verify/cleanup/resource evidence
and the five worker `end` records.

## Still open

- **Physical Ethernet (review item 1)**: deferred by user; unchanged.
- Review comment is on hold per user instruction; PR body not updated.
  Board is left running the new Starry kernel; `/dev/shm`=0; old `/root/robot-bench-run`
  retained; new package in `/root/robot-bench-review`.
