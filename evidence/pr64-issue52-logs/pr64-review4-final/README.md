# PR #64 / Issue #52 — final review-round ROCK 4D evidence

Tested on 2027-01-01 via COM12.

- Code under test: `fe714442a16c718f826498ccaffc02e3ad8ea069` (includes `0aa4ba85`)
- Flashed aarch64 image SHA-256: `36df9367523ff1a80d3fbf49fa1a55d9068d69ebb3f4e5a58d2da729100cf2bf`
- Image size: 11063296 bytes
- Build: `cargo xtask starry build --preset rock-4d` (success; see `pr64-final-build.log`)
- Host: ax-driver 64 passed / 0 failed; rockchip-pm 9 passed / 0 failed

## Board sequence and results

1. Boot the flashed image, run `opp start`, wait for the first idle gate.
   `pr64-final-enable-capture.txt` contains the OPP start result and
   `rknpu idle power gated: NPU power domains and clocks off`.
2. With the NPU gated, run `opp get`. `pr64-final-gatedget-capture.txt`
   records rc=0 and `before=700000000,775000 ret=0 after=700000000,775000`;
   no `rknpu idle power restored` appears.
3. Run `pr64-final-repeat.sh` (copied to `/tmp/pr64-final-repeat.sh` on the
   board): 40 alternating runs, odd A/core0/mask1 and even B/core1/mask2,
   five frames each. `pr64-final-repeat-capture.txt` records all 40
   `PR64_REPEAT ... rc=0 END 0 0 5` lines and script rc=0.
   - `rknpu idle gate: entering clock-gated state`: 40
   - `rknpu idle power gated: NPU power domains and clocks off`: 40
   - `rknpu idle power restored: NPU power domains and clocks on`: 40
   - `failed`, `Quarantined`, `not confirmed`, `Timeout`, `panic`: 0 each
4. After round 40 returned to the gated state, run `opp get` again.
   `pr64-final-after40.txt` records rc=0, before/after 700000000,775000,
   and no wake log.

The two lookup captures show that a read from the gated state returns the
last confirmed OPP without waking the NPU. Each restored log follows the
successful power-on sequence and hardware readback checks; each gated log
follows the successful power-off sequence and CLKGATE clear/readback check.

## Files

- `pr64-final-enable-capture.txt`: fresh boot, `opp start`, first gate
- `pr64-final-gatedget-capture.txt`: gated-state `opp get` before the repeat
- `pr64-final-repeat-capture.txt`: full 40-round serial capture
- `pr64-final-after40.txt`: gated-state `opp get` after round 40
- `pr64-final-repeat.sh`: repeat script executed on the board
- `pr64-final-host-ax-tests.log`: final ax-driver host test output
- `pr64-final-host-pm-tests.log`: final rockchip-pm host test output
- `pr64-final-build.log`: final aarch64 build output

Captures are verbatim serial output with ANSI escape sequences.