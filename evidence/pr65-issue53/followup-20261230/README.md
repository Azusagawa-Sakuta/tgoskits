# ROCK 4D follow-up validation (2026-12-30)

This directory contains fresh ROCK 4D results for the follow-up to PR #65
and issue #53.  The normal-board kernel is the same PR65 image used by
clean-run3: source commit `cf7ea99dd3975c6dd37de63c3d22f7306c11da2d`,
image SHA-256
`f345ef80e871578fec0f062608b02b6e7957d69ee5d52db578721380da5459c4`.
The trace round used a temporary instrumented image; the normal PR65 image
was restored on the SD card afterwards.

## task8

`task8/console.txt` is the complete serial capture from a clean boot through
the three stages.  `task8/run-record.json` is the stage record made from that
capture, `task8/manifest.json` is the sealed v2 manifest, and
`task8/trial.tar.gz` is the complete trial directory (71 sealed artifacts,
including this console and record).  `task8/check.log` is the output of:

```text
python3 -B board_regression.py check-task8 .../eight \
  --placement .../eight/placement
```

It exited 0: compare 5 transitions, cycle 6, placement 4; fixed common window
60.999435815 s and dynamic common window 61.002221359 s; `PASS 15 ordered
transitions`.  `task8/trial.tar.gz` SHA-256 is
`0938acd33110bb3df5f14a707014de254d4ee777f0f56d1fea9ee885db58f58a`.

Two earlier captures from the same session are kept under `task8/rejected/`:
`serial-drop-a.txt` has 15 load and 59 opp records (one compare-stage readback
was interleaved/truncated), and `serial-drop-b.txt` likewise lacks one
cycle-stage record.  The new stage recorder rejected both incomplete captures
before any transition check.

## task7 normal collection

`task7/logs.tar.gz` contains the frame logs, reference logs, `complete`,
`inputs.sha256`, `hardware.csv` is intentionally not present in this normal
run.  `task7/verify.log` is the output of `task7/verify.py` (exit 0).
With target 60 s and actual soak request 65 s, soaka matched 1058/1058 frames
with a 65.054 s measured window, soakb matched 24179/24179 with a 65.001 s
window, and the common measured window was 65.001474205 s.

## task7 strict hardware validation

`task7-traced/logs-and-raw.tar.gz` contains the fresh run's frame logs,
`same.raw`/`split.raw` (12723 records each), `busy.raw` (425 records), and
`complete`.  `trace/convert.py` produced `hardware.csv` and `reclaim.csv`
(kept here with their verification output), and
`task7/verify.py ... --require-hardware` exited 0:

- same core: confirmed in-flight overlap and dispatch-to-completion overlap
  are both 0 ms;
- split: confirmed in-flight overlap 656.269668 ms, upper bound 659.072122 ms;
- busy: last close observed inside the first confirmed in-flight interval,
  GEM reclaimed without a subsequent request;
- `reclaim.csv`: `Operational,134833670266,134833672498,0,8388608`.

The run used `trace.patch` re-aligned to the merged integration base
`246adbced6284f4200fa3012b6450d007b85ed30`; its SHA-256 is
`69b2f530f2e87ea7cede16144a0bba78bba7681a900312c1f3d217f13826173c`.
The static `capture` SHA-256 was `119ec30a0acae37f53cf6c8babb4146598f0cecbee24ba58647ba25c1c5f145f`.
`task7-traced/console.txt` is the board console for that run.

`hardware.csv` SHA-256: `a1aca1132ce72726a2531e81166d2d8ffe7308cb81a4b4f8f873cb58cabd9931`.
`reclaim.csv` SHA-256: `9dbf23c66c0b20efb31e86b224b8c50d44a37df3e7c23b1f01de84a769ab248d`.

## smoke

`smoke/console.txt` is the serial output of the exact updated shell from
the smoke TOML on the normal image after a clean reboot.  Fixed and dynamic
each reported `END 0 0 170`; both `opp get` readbacks were
`before=700000000,775000 ret=0 after=700000000,775000`; the summary was
`idle_before:1,idle_after:1,ok:1`, followed by
`STARRY_ROCK4D_REGRESSION_SMOKE_OK seconds=10 fixed_count=170 dynamic_count=170`
and exit status 0.
