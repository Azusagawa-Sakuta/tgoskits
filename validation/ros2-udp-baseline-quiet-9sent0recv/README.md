# Quiet baseline: mixed UDP camera 9 sent / 0 received

This directory completes the raw baseline cited in
`validation/ros2-udp-loopback-report.md` (§1, "de2ca5d … camera 只发 9 帧、收 0 帧").
The original run lost the serial console before the supervisor wrote
`summary.json`; the worker `end` records and the full manifest survived.

Raw source: `validation/issue70-baseline-quiet/quiet-mixed-udp/` (copied verbatim into `raw/`).

## Run identity

- run_id: `rb_a2bd06385c3d`
- StarryOS host: `Linux starry 10.0.0 aarch64`
- mode: `concurrent`, workload `mixed`, transport `udp`, qos `reliable`,
  processes `5`, duration `3.0 s`, depth `8`, stagger `150 ms`
- kernel log label in the report: `de2ca5d` (StarryOS, War level)
- worker SHA-256: `71a45f0bda43d93b3dc557c6d9d24bc56e8420ecaa5e206eaa2418509ce01a72`
- manifest profile SHA-256: `4300856c2775bc3913e5eb1f6132bed853c6873310783a4c7030e069190ccd2c`
  (transport.xml in `raw/` matches this hash)
- No `summary.json` in the archive — the derived summary below is reconstructed
  only from the final `RB {"event":"end",...}` lines in `raw/round-0001/w*-g0.log`.

## Observed result (from raw logs)

`raw/round-0001/w2-g0.log` (camera + control):
```json
{"name":"camera","sent":9,"first_ns":33823732778,"last_ns":36374707595,"inputs":{}}
```
`raw/round-0001/w0-g0.log` (lidar + vision):
```json
"vision": {..."inputs":{"camera":{"received":0,...,"sum_ns":0,...}}}
```
Thus **camera sent 9 / vision received 0**; the run is a FAIL baseline,
not a passing measurement. Other nodes in the same window: lidar 30/30,
imu 600/600, estimate→decision 600/600, cloud received 30, cloud sent 27,
decision received 27 (cloud) / 600 (estimate) / 0 (vision), feedback/chassis 0.

## Script summary (`summarize.py`)

`python3 summarize.py` parses the raw end records and writes
`derived-summary.json` (also includes SHA-256 of every raw file and the
old-release script hashes). It reports:

```json
{"status": "FAIL", "camera_sent": 9, "vision_camera_received": 0}
```

Old-release script/template summary (from `old-release-SHA256SUMS`, copied from
`validation/issue70-release/robot-bench-humble-arm64.tar.xz`):

| file | SHA-256 |
|---|---|
| `workload.py` | `73e33f474c78eed8d9873a6668481881360ec2bf9cd59ec427ac372627c803ce` |
| `bench.py` | `c84b2fd267d60741ce1c34c1bb8c515c7e7f02d10afebab3a7310300b89d2ca8` |
| `verify.py` | `7668556af79ecf7eef68afefcef7ef5f9a7ad2b71c2fe4dae9332fc75d7d4280` |
| `robot-worker` | `71a45f0bda43d93b3dc557c6d9d24bc56e8420ecaa5e206eaa2418509ce01a72` |
| `robot-bench` | `78f641abb9efdc7804100325484e2880421f09111bd93e6289c4b00a38e78222` |

This baseline was produced with the **old workload template** (`workload.py`
hash above; UDP receiveBuffer 212992, maxMessageSize 16384, camera rate 30 Hz),
not the final template used by this PR. It is retained only as the historical
baseline cited in the report; it is not a claim about the final fastpath6
configuration. See `validation/ros2-udp-template-versions.md`.
