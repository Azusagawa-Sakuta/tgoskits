#!/bin/sh
# Keep the script and both binaries together. Only the case paths are variable.
set -eu
bin=$(dirname "$0")
# case-order is generated from make_clip.CASES on the build host.
if [ "$#" = 1 ] && [ "$1" = --matrix ]; then
    mkdir results
    cat /proc/vdpu383 >results/before
    while IFS= read -r name; do
        dir="cases/$name"
        mkdir "results/$name"
        sha256sum "$dir/clip.h264" >>results/inputs.sha256
        cat /proc/vdpu383 >"results/$name/before"
        rc=0
        sh "$0" "$dir" </dev/null || rc=$?
        printf '%s exit %s\n' "$name" "$rc" >>results/verification.txt
        cat /proc/vdpu383 >"results/$name/after"
        [ "$rc" = 0 ] || exit "$rc"
        cp "$dir/sw.log" "$dir/hw.log" "results/$name/"
    done <"$bin/case-order"
    cat /proc/vdpu383 >results/after
    test -s results/verification.txt
    exit
fi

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
    if [ "$1" = hw ]; then
        # Bind the hardware run to this exact software capture, including timings.
        sw=$(sha256sum < "$dir/sw.log")
        printf 'SW_LOG %s\n' "${sw%% *}" >> "$log"
    fi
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
