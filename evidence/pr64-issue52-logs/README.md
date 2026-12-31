# PR #64 / Issue #52 ROCK 4D serial evidence

These are the raw COM12 captures referenced from PR #64. They are published on a
separate evidence branch so they are not part of the pull-request code diff.

## Final review round (2027-01-01)

- Code under test: `fe714442a16c718f826498ccaffc02e3ad8ea069`
- Image SHA-256: `36df9367523ff1a80d3fbf49fa1a55d9068d69ebb3f4e5a58d2da729100cf2bf`
- Details and commands: [pr64-review4-final/README.md](pr64-review4-final/README.md)
- Final ROCK 4D results: 40/40 rounds `rc=0 END 0 0 5`; 40 gates and
  40 restores; no failed, quarantined, unconfirmed, timeout, or panic logs.
  The gated-state `opp get` returned 700 MHz / 775 mV without waking, both
  before and after the repeat. Full captures and host/build logs are in the
  subdirectory.

## Earlier full power-domain gating (2026-12-25; superseded by the 2027-01-01 final round)

- Kernel: `artifacts/starryos-issue52-pmfull2.bin` in the author's local workspace
- Kernel SHA-256: `44095f1b9c448c72410714d349b0e9d76726e146799c0675b412034fa260b579`
- Code under test: `ee9c1b12c9896a527ca80e8325b294bf1ebd5517`
- `issue52_pmfull2_first_capture.txt`: fresh-boot capture; after `opp start`, NPU reaches 700 MHz/775 mV and logs `rknpu idle power gated: NPU power domains and clocks off`.
- `issue52_pmfull2_resume1_capture.txt`: first real submission after gating; logs `rknpu idle power restored: NPU power domains and clocks on`, OPP readback 700 MHz/775 mV then 800 MHz/800 mV, `END 0 0 5`.
- `issue52_pmfull2_repeat_capture.txt`: 20 alternating A(core0)/B(core1) runs through `bench-fixed`, five frames per run. Summary from the capture: 20 `rknpu idle power restored`, 20 `rknpu idle power gated`, no `Timeout`, `Quarantined`, or panic; each round prints `REPEAT n model=... rc=0 END 0 0 5`.

## Earlier clock-only safety point

- Kernel SHA-256: `17f4350cf67327e42c7147ccfbac879012d5c55825f06f6f95ae5d5611580f4c`
- Commit: `97e2cc287dd9d96843a1bf64e49a246ab803a28d`
- `issue52_clockonly_first_capture.txt`, `issue52_clockonly_resume1_capture.txt`, `issue52_clockonly_repeat_capture.txt`: the earlier safe implementation that only disables NPU clocks and keeps power domains on. The repeat capture likewise has 20 gated and 20 restored cycles with every round `END 0 0 5`.

## Review regression run (2026-12-25)

- `host-ax-tests.log`: `cargo test --locked -p ax-driver --features host-test,rknpu --lib -- --test-threads=1` after the review fix; 62 passed, 0 failed.
- `host-pm-tests.log`: output of the maintainer-provided `run-pm64.sh` host harness; both `review_probe` tests passed.

The captures contain ANSI escape sequences from the board console. They are
provided verbatim; `artifacts/issue52_*` paths in the PR body refer to the
author's local artifact directory before they were copied into this branch.
