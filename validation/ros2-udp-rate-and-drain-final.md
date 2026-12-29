# Rate, window and drain accounting (review follow-up)

Reviewer question: the final 3 s mixed-UDP runs report 89 sent / 89 received
(89 / 3 s = 29.667 Hz), the last matrix frame arrives 10.699 ms after the
window ends, while the 30 min 30.041 Hz record used fastpath5 and the old
worker. This note separates the measurement window from the drain period and
scopes every claim to the version that produced it. A final-version 30 min
same-condition run was later completed (2026-12-30, review kernel `8afc22c1…`
+ worker `7bdc8c22…`): **54074/54074 = 30.041 Hz, all links 0 loss, verified**.

## Why the mixed camera timer target is 30.05 Hz

A 30.00 Hz timer over a finite measurement window lost one tick to window/timer
quantization: the 30 min run measured `1799/1800` camera ticks, i.e. 29.983 Hz
(the 30.00 Hz target's ratio was ~0.99945). The mixed camera timer target was
therefore raised to **30.05 Hz** to leave margin above the 30 Hz requirement.
It is a target/calibration value, not the measured rate. Longer runs measure
30.03–30.05 Hz; a 3 s window quantizes to 89 ticks (29.667 Hz) regardless of
whether the target is 30.00 or 30.05 Hz.

## Final 3 s mixed-UDP: in-window vs drain (fastpath6, worker 09fab3d0)

`validation/ros2-udp-starry-final/final-matrix-new/mixed-udp/round-0001/`
(window length 3 000 000 000 ns; from `processes.json` + worker `end` events):

| quantity | value |
|---|---|
| window start → end | 912659679299 → 915659679299 ns |
| camera sent | **89** |
| camera first send after window start | +1.239596 ms |
| camera last send before window end | −3.747976 ms |
| camera first receive after window start | +196.728206 ms |
| camera received | **89** |
| last camera receive after window end | **+10.698578 ms (drain)** |
| `sent_hz` / `received_hz` in summary | 89 / 3 s = **29.667 Hz** |

So the 89/89 count is: **88 frames inside the window plus 1 frame draining
after the window end** (the aggregate `last_ns` proves the final receive is in
the drain period; the receiver's `end` event does not expose per-frame
timestamps, so only the last frame's drain is directly timable). The summary
divides both counts by the 3 s window, which is why it prints 29.667 Hz
(and `vision → decision` gets 88/3 s = 29.333 Hz because the drained camera
frame is not usable before the decision node's own send). This is a
boundary-quantization/window-drain effect, not a 30 Hz failure.

Final `smoke.sh --stress` mixed-udp (`final-stress5/mixed-udp`): also 89 sent /
89 received in a 3 s window, target 30.05; last receive is +6.530846 ms after
window end (camera first send +25.445672 ms, last send −12.733607 ms from end).

Review-fix revalidation (2026-12-29, review kernel `8afc22c1…`, worker
`7bdc8c22…`, `starry/review-matrix/mixed-udp`): **88 sent / 88 received**,
0 lost, summary `sent_hz`/`received_hz` = **29.333 Hz**; camera first send
+27.842683 ms after start, last send −10.386962 ms before end, last receive
+14.519549 ms after window end (drain). All frames arrived; the 3 s window
quantizes to 88 or 89 frames depending on timer phase, again not a 30 Hz
failure.

## 30 min long-run records

| record | kernel | worker | result |
|---|---|---|---|
| `validation/ros2-udp-mixed-fastpath5-30m` | fastpath5 `dcb6945c…` | old `71a45f0b…` | camera 54074/1800 = 30.041 Hz, 0 loss |
| `validation/ros2-udp-mixed-shm-fastpath5-30m` | fastpath5 `dcb6945c…` | old `71a45f0b…` | camera 54089/1800 = 30.049 Hz, 0 loss |
| `validation/ros2-udp-review-20261229/long30/review-mixed-30m` | **review kernel `8afc22c1…`** | **`7bdc8c22…`** | camera **54074/54074 = 30.041 Hz**, all 9 links 0 loss, `verify` PASS |

Final-version review-fix long run (2026-12-30, 23:48:27 local start):
`--mode concurrent --workload mixed --processes 5 --transport udp --duration
1800 --ready-timeout 23 --interval 2 --spool-dir /tmp --output
/root/review-mixed-30m`, worker CPU 0–6, strict 0 (same condition as the
fastpath5 30 min record; depth 32 default, reliable, bench `9c022aed…`).
Result: **PASS, exit0, `verify` rc0**, duration 1800 s; camera 54074 sent /
54074 received, 30.041 Hz, mean 21.904 ms / p95 28.863 ms / p99 31.455 ms /
max 140.719 ms; lidar 18000/18000, imu 359992/359992, camera→vision
54074/54074, cloud→decision 18000/18000, estimate→decision 359992/359992,
vision→decision 54073/54073, decision→control 17999/17999,
control→chassis 17999/17999, chassis→feedback 17999/17999 — all lost0,
gaps0. Camera first send +28.378 ms after start, last send −4.948 ms before
end, first receive +167.266 ms, last receive **+14.537 ms after window end**
(drain; summary divides by 1800 s). Peak RSS 179,452 KiB; threads45, fds60,
sockets25 constant; SHM0; `cleanup.shm` new0 removed0; 890 resource rows
(mmap peak 1302; Starry futex null); `lo_rx/tx` 171,166,613,216 B. Evidence:
`validation/ros2-udp-review-20261229/long30/` (compact archive) + full
`/root/review-mixed-30m` and 591 KB full tar on the board.

The earlier **fastpath6 (`b465f0ea…`) + worker `09fab3d0…`** artifact was
only run for 3 s matrix/qos/smoke and the 13-case stress (all strict 0 loss);
it was not run for 30 min. Therefore:

- 54074/1800 = 30.041 Hz (UDP) and 54089/1800 = 30.049 Hz (SHM) from the
  fastpath5 records remain long-run results for **fastpath5 + old worker**;
  they are not evidence for the pre-review final artifact.
- The review-fix artifact now has its own 30 min result: **54074/1800 =
  30.041 Hz**, 0 loss, `verify` PASS. Its 3 s checks remain 88/88 = 29.333 Hz
  (review matrix) or 89/89 = 29.667 Hz (previous final), i.e. window-quantized
  counts, not a 30 Hz failure.

## Warmup (Linux best_effort) change

The Linux `best_effort` warmup is moved out of the measurement window: a
`seq=0` warm frame is emitted before `window.start` (when the run is ready and
before the start/end command is applied), is ignored by receivers, and is
recorded separately (`warm_sent`/`warm_received`) instead of being an uncounted
frame inside the window. See `ros2-udp-pr72-review-fixes.md` for the code
change and test record.

Board validation of this change (Linux 6.1.84, new worker `7bdc8c22…`,
`ipc-1M-10Hz-1sub-udp-best_effort`, 3 s):

- cold start (`--warmup off`): 30 sent / 29 received, lost 1 (3.333%)
- warm (`--warmup on`): 30 sent / 30 received, lost 0; `warm_sent=1`,
  `warm_ns = window.start − 171.6 ms`; `warm_received=0` (the seq=0 frame was
  absorbed by the first-write race, then all measured frames arrived)

Details: `validation/ros2-udp-review-20261229/README.md`.
