#!/usr/bin/env python3
"""Seal and verify the evidence bundle for a ROCK 4D board regression.

This host-side tool is intentionally independent of a particular probe.  A
manifest binds one run to its kernel commit/image and hashes every file that
the task-specific verifier consumes.  It never talks to a board.
"""
import argparse
import datetime
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parent
SCHEMA = "rock4d-regression-v1"
HEX40 = re.compile(r"[0-9a-f]{40}")
HEX64 = re.compile(r"[0-9a-f]{64}")


class ManifestError(ValueError):
    pass


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def require(condition, message):
    if not condition:
        raise ManifestError(message)


def relative_file(root, name):
    candidate = PurePosixPath(str(name).replace("\\", "/"))
    require(not candidate.is_absolute() and ".." not in candidate.parts,
            f"path escapes trial directory: {name}")
    path = root.joinpath(*candidate.parts)
    require(not path.is_symlink() and path.is_file(), f"expected a regular file: {name}")
    return candidate.as_posix(), path


def snapshot(root, *, ignore=()):
    files = {}
    for path in sorted(root.rglob("*")):
        require(not path.is_symlink(), f"symlink not allowed in evidence: {path.relative_to(root)}")
        if not path.is_file():
            continue
        name = path.relative_to(root).as_posix()
        if name in ignore:
            continue
        files[name] = {"size": path.stat().st_size, "sha256": sha256_file(path)}
    return files


def seal(root, *, suite, commit, image, console_logs=(), ignore=()):
    root = Path(root).resolve()
    require(root.is_dir(), "trial directory does not exist")
    require(bool(re.fullmatch(r"[a-z0-9][a-z0-9_-]*", suite)), "invalid suite name")
    require(HEX40.fullmatch(commit), "commit must be a full 40-digit lowercase hex id")
    image = Path(image)
    require(image.is_file(), "kernel image does not exist")
    image_sha = sha256_file(image)
    normalized_consoles = []
    for name in console_logs:
        canonical, _ = relative_file(root, name)
        require(canonical not in normalized_consoles, f"duplicate console: {name}")
        normalized_consoles.append(canonical)
    return {
        "schema": SCHEMA,
        "suite": suite,
        "created_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "source": {"commit": commit, "image_sha256": image_sha},
        "console_logs": normalized_consoles,
        "artifacts": snapshot(root, ignore=ignore),
    }


def write_seal(root, output, **kwargs):
    root = Path(root).resolve()
    output = Path(output).resolve()
    require(root in output.parents or output == root / "manifest.json",
            "manifest must be written inside its trial directory")
    require(not output.is_symlink(), "manifest path is a symlink")
    manifest = seal(root, ignore=(output.relative_to(root).as_posix(),), **kwargs)
    output.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return manifest


def verify(root, manifest_path=None):
    root = Path(root).resolve()
    path = Path(manifest_path).resolve() if manifest_path else root / "manifest.json"
    try:
        manifest = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise ManifestError(f"invalid manifest: {error}") from error
    require(isinstance(manifest, dict) and manifest.get("schema") == SCHEMA, "unsupported manifest schema")
    require(set(manifest) == {"schema", "suite", "created_utc", "source", "console_logs", "artifacts"},
            "unexpected manifest fields")
    datetime.datetime.fromisoformat(manifest["created_utc"])
    source = manifest["source"]
    require(isinstance(source, dict) and set(source) == {"commit", "image_sha256"}, "invalid source")
    require(isinstance(source["commit"], str) and HEX40.fullmatch(source["commit"]), "invalid source commit")
    require(isinstance(source["image_sha256"], str) and HEX64.fullmatch(source["image_sha256"]),
            "invalid source image hash")
    require(isinstance(manifest["console_logs"], list), "invalid console list")
    for name in manifest["console_logs"]:
        require(isinstance(name, str), "console name must be a string")
        relative_file(root, name)
    saved = manifest.get("artifacts")
    require(isinstance(saved, dict) and saved, "manifest has no artifacts")
    for name, record in saved.items():
        require(isinstance(name, str), "artifact name must be a string")
        candidate = PurePosixPath(name.replace("\\", "/"))
        require(not candidate.is_absolute() and ".." not in candidate.parts,
                f"path escapes trial directory: {name}")
        require(isinstance(record, dict) and set(record) == {"size", "sha256"}, f"invalid record {name}")
        require(isinstance(record["size"], int) and record["size"] >= 0, f"invalid size {name}")
        require(isinstance(record["sha256"], str) and HEX64.fullmatch(record["sha256"]),
                f"invalid digest {name}")
    actual = snapshot(root, ignore=(path.relative_to(root).as_posix()
                                    if root in path.parents else path.name,))
    missing = sorted(set(saved) - set(actual))
    extra = sorted(set(actual) - set(saved))
    require(not missing, f"missing artifacts: {missing}")
    require(not extra, f"unexpected artifacts: {extra}")
    for name in sorted(saved):
        require(actual[name] == saved[name], f"modified artifact: {name}")
    require(set(manifest["console_logs"]) <= set(saved), "console log is not a sealed artifact")
    return manifest


def check_task8(args):
    if args.manifest:
        manifest = verify(args.root, args.manifest)
        require(manifest["suite"] == "task8", "manifest is not for task8")
    command = [sys.executable, "-B", str(ROOT / "task8" / "check_board.py"), str(args.root)]
    for flag, value in (("--repeat", args.repeat), ("--placement", args.placement)):
        if value:
            command.extend([flag, str(value)])
    if args.console:
        command.append("--console")
        command.extend(str(path) for path in args.console)
    return subprocess.call(command)


def _verified_manifest(root, manifest_path, suite):
    manifest = verify(root, manifest_path)
    require(manifest["suite"] == suite, f"manifest is not for {suite}")


def check_task7(args):
    _verified_manifest(args.root, args.manifest, "task7")
    command = [sys.executable, "-B", str(ROOT / "task7" / "verify.py"), str(args.root)]
    if args.require_hardware:
        command.append("--require-hardware")
    return subprocess.call(command)


def check_task9(args):
    _verified_manifest(args.root, args.manifest, "task9")
    command = [sys.executable, "-B", str(ROOT.parent / "rock-4d-vdpu383" / "replay.py"),
               "--results", str(args.root)]
    if args.cases:
        command.extend(["--cases", str(args.cases)])
    if args.require_health:
        command.append("--require-health")
    return subprocess.call(command)


def parser():
    result = argparse.ArgumentParser(description=__doc__)
    commands = result.add_subparsers(dest="command", required=True)
    seal_parser = commands.add_parser("seal", help="seal a trial's raw evidence")
    seal_parser.add_argument("root", type=Path)
    seal_parser.add_argument("--suite", required=True)
    seal_parser.add_argument("--commit", required=True)
    seal_parser.add_argument("--image", type=Path, required=True)
    seal_parser.add_argument("--console", action="append", default=[])
    seal_parser.add_argument("--output", type=Path)
    verify_parser = commands.add_parser("verify", help="verify every sealed file")
    verify_parser.add_argument("root", type=Path)
    verify_parser.add_argument("--manifest", type=Path)
    check_parser = commands.add_parser("check-task8", help="verify a manifest then the task8 evidence")
    check_parser.add_argument("root", type=Path)
    check_parser.add_argument("--repeat", type=Path)
    check_parser.add_argument("--placement", type=Path)
    check_parser.add_argument("--console", type=Path, nargs="+")
    check_parser.add_argument("--manifest", type=Path)
    for task in ("task7", "task9"):
        task_parser = commands.add_parser(f"check-{task}", help=f"verify a manifest then {task} evidence")
        task_parser.add_argument("root", type=Path)
        task_parser.add_argument("--manifest", type=Path)
        if task == "task7":
            task_parser.add_argument("--require-hardware", action="store_true")
        else:
            task_parser.add_argument("--cases", type=Path)
            task_parser.add_argument("--require-health", action="store_true")
    return result


if __name__ == "__main__":
    arguments = parser().parse_args()
    try:
        if arguments.command == "seal":
            target = arguments.output or arguments.root / "manifest.json"
            manifest = write_seal(arguments.root, target, suite=arguments.suite,
                                  commit=arguments.commit, image=arguments.image,
                                  console_logs=arguments.console)
            print(f"PASS sealed {len(manifest['artifacts'])} artifacts -> {target}")
        elif arguments.command == "verify":
            manifest = verify(arguments.root, arguments.manifest)
            print(f"PASS manifest {manifest['suite']} {manifest['source']['commit']} "
                  f"{len(manifest['artifacts'])} artifacts")
        elif arguments.command == "check-task8":
            raise SystemExit(check_task8(arguments))
        elif arguments.command == "check-task7":
            raise SystemExit(check_task7(arguments))
        else:
            raise SystemExit(check_task9(arguments))
    except ManifestError as error:
        print(f"FAIL: {error}", file=sys.stderr)
        raise SystemExit(1)
