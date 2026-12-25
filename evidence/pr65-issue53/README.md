# PR #65 / Issue #53 task8 evidence

This separate evidence branch is not part of the pull-request code diff.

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
