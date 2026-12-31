#!/bin/sh
set -u
cd /opt/pr64-review4-final || exit 1
ld=/opt/ros2-loopback/lib/ld-linux-aarch64.so.1
lib=/opt/rk3576-npu-demo:/opt/ros2-loopback/lib
i=1
while [ "$i" -le 40 ]; do
    if [ $((i % 2)) -eq 1 ]; then
        model=A
        mask=1
    else
        model=B
        mask=2
    fi
    "$ld" --library-path "$lib" /opt/pr36-test/bench-fixed \
        "$model" "$mask" 5 "rep$i" - run >"rep$i.log" 2>&1
    rc=$?
    end=$(grep '^END ' "rep$i.log" || true)
    echo "PR64_REPEAT $i model=$model mask=$mask rc=$rc $end"
    sleep 1
    i=$((i + 1))
done
echo PR64_FINAL_REPEAT_DONE
