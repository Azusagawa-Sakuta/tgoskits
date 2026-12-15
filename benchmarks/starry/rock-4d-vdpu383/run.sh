#!/bin/sh
# Keep the script and both binaries together. Only the case paths are variable.
set -eu
bin=$(dirname "$0")
both=yes
if [ "${1:-}" = --software-only ]; then
    both=no
    shift
fi
[ "$#" -gt 0 ] || { echo "usage: sh run.sh [--software-only] CASE..." >&2; exit 2; }

run() {
    log="$dir/$1.log"
    raw="$dir/$1.nv12"
    input=$(sha256sum < "$dir/clip.h264")
    printf 'INPUT %s\n' "${input%% *}" > "$log"
    "$bin/$2" "$dir/clip.h264" "$raw" "$w" "$h" "$warmup" "$measured" >> "$log"
    output=$(sha256sum < "$raw")
    printf 'OUTPUT %s\n' "${output%% *}" >> "$log"
}

for dir do
    read -r w h warmup measured < "$dir/params"
    echo "$dir"
    run sw software
    if [ "$both" = yes ]; then
        run hw hardware
    fi
done
