# PR #65 / Issue #53 task8 evidence

This separate evidence branch is not part of the pull-request code diff.

## Final clean-boot run (2026-12-25)

`evidence/pr65-issue53/clean-run3/` contains the fresh ROCK 4D run used for
the final review evidence:

- source commit `cf7ea99dd3975c6dd37de63c3d22f7306c11da2d`;
- kernel image SHA-256 `f345ef80e871578fec0f062608b02b6e7957d69ee5d52db578721380da5459c4`;
- clean boot followed in the raw serial log by `compare.sh`, `cycle.sh` and
  `placement.sh`; all three returned 0 and the done marker was received;
- `check.log` is the one-command output, exit status 0: fixed common window
  60.906178373 s (997 and 21205 matching frames), dynamic common window
  61.001740978 s (995 and 21073 matching frames), three single-core cycles
  PASS, same/split 840/840, and 15 ordered transitions PASS;
- `manifest.json` is the new format with environment, command, UTC start/end,
  result PASS, and image/DTB/loader/model/input digests;
- `trial.tar.gz` is the complete assembled trial and
  `clean-boot-console.txt` is the raw serial log;
- `short-failure.log` is the same verification on a copy with the final 20
  fixeda frames removed and the manifest resealed: exit 1,
  `ValueError: short run fixeda`. `short-manifest.json` is its resealed
  manifest. The negative sample uses actual data from this run.

`evidence/pr65-issue53/smoke/` contains the raw serial output from executing
the exact shell content of `regression-smoke/board-rock-4d.toml` on the board
after a clean reboot. The script ran 10 s fixed and 10 s dynamic inference:
both END lines were `END 0 0 170`, the dynamic phase read back 700 MHz/775 mV,
the script printed
`STARRY_ROCK4D_REGRESSION_SMOKE_OK seconds=10 fixed_count=170 dynamic_count=170`
and exited 0. `cargo xtask starry test board --list` discovers the case as
`regression-smoke [rock-4d]`; the board runner itself requires the test
service/transport and was not used for this serial capture.

## Provenance

- Raw ROCK 4D task8 trial: `trial-06` (archived real-device capture from 2026-12-22).
- Kernel commit: `1b27b8acd7e94ef1eaf2300a5573aab170b1a78c`.
- Kernel image SHA-256: `02888b2238aa5d5673855dd2708b40899e3c72e6729fa320c52dd4f7de1fdf63`.
- The trial directory is sealed with the new `board_regression.py` manifest format
  (`run` includes board/status, command, result, image/model/input digests).
- `trial-06-full.tar.gz` contains the complete original directory and resealed
  manifest. The short copy removes the last 20 `fixeda.log` R records and
  reduces the END count by 20, then is resealed; its changed `fixeda.log`,
  manifest and failure output are kept alongside the archive.

## Files

- `full-check.log`: `python3 -B board_regression.py check-task8 ...` output for the
  resealed real archive; exit status 0. It prints both process windows, both
  common windows, all per-frame match counts, same/split placement and the
  15-transition PASS.
- `short-check.log`: the same command for the intentionally shortened copy;
  exit status 1 with `ValueError: short run fixeda`.
- `trial-06-full/manifest.json` and `trial-06-short/manifest.json`: readable
  manifests from the two copies.
- `trial-06-full.tar.gz`: complete raw directory.
- `trial-06-short/fixeda.log` and `trial-06-short/manifest.json`: the changed
  input and resealed manifest of the deliberately short negative sample.

The archived original run was on commit `1b27b8a`, before the review changes in
PR #65. It is retained as real-device evidence and was resealed/rechecked with
the new host verifier. A fresh clean-boot run on the new branch is recorded
separately when the board is available; this archive is not presented as that
new run.

## Follow-up validation (2026-12-30)

See [followup-20261230/README.md](followup-20261230/README.md) for the fresh
ROCK 4D results for the follow-up to #65: sealed v2 task8 evidence, measured
task7 windows, `--require-hardware` trace validation, and updated smoke
readbacks.  These files are separate from the PR code diff.
