#!/bin/sh
# Replay on a separate local ROS domain. Never loads the drive library.
set -eu
. /tmp/r4t5/env.sh
export ROS_DOMAIN_ID=67
export PYTHONPATH="/tmp/r4t5/aim:/tmp/r4t5:$PYTHONPATH"
tag=${1:-replayv6}
case "$tag" in ''|?|[!a-z]*|*[!a-z0-9]*) exit 2;; esac
[ ! -e "$tag-control.log" ] && [ ! -e "$tag-vision.log" ] || exit 3
mkdir bench.lock || exit 4
trap 'rmdir bench.lock' EXIT
rm -f aim/quit
sha256sum -c aim/aim.sha256 >/dev/null
python3 -B -u aim/replay.py control > "$tag-control.log" 2>&1 & pid=$!
a=0; b=0
python3 -B -u aim/replay.py source > "$tag-vision.log" 2>&1 || a=$?
wait "$pid" || b=$?
tail -5 "$tag-vision.log"
tail -4 "$tag-control.log"
echo RESULT "$tag" "$a" "$b"
[ "$a$b" = 00 ]
