#!/bin/sh
# Run in the directory containing output, inputs.sha256 and 1080-*.
set -eu
mode=$1
dest=$2
case "$mode" in baseline|cached) ;; *) exit 2 ;; esac
mkdir "$dest"
cp inputs.json inputs.sha256 "$dest/"
sha256sum output > "$dest/binary.sha256"
sha256sum -c inputs.sha256
./output "$mode" --probe
test -r /proc/vdpu383 || { echo 'VDPU383 unavailable'; exit 3; }

state() {
    echo "stage=$1 policy=unchanged"
    for cpu in 0 4; do
        for name in scaling_governor scaling_cur_freq; do
            file=/sys/devices/system/cpu/cpu$cpu/cpufreq/$name
            value=unavailable
            if test -r "$file"; then value=$(cat "$file") || value=unavailable; fi
            echo "cpu$cpu.$name=$value"
        done
    done
    if test -r /proc/meminfo; then cat /proc/meminfo; fi
    cat /proc/vdpu383
}

for core in 0 4 default; do
    for kind in ip idr; do
        stem="$kind-$core"
        echo "$mode $stem"
        state "before-$stem" >> "$dest/state.txt"
        ./output "$mode" "$kind" "$core" "$dest/$stem.log"
        state "after-$stem" >> "$dest/state.txt"
        sync
    done
done
(cd "$dest" && sha256sum *.log state.txt inputs.json inputs.sha256 binary.sha256 > results.sha256)
echo "OUTPUT_CAPTURE_COMPLETE $mode"
