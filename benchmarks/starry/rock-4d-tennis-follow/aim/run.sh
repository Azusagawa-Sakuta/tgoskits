#!/bin/sh
# Continuous supervised tracking. The default action never opens the ESP32.
set -eu
. /tmp/r4t5/env.sh
export ROS_DOMAIN_ID=66
export PYTHONPATH="/tmp/r4t5/aim:/tmp/r4t5:$PYTHONPATH"
[ "$#" -ge 1 ] && [ "$#" -le 2 ] || exit 2
tag=$1
seconds=300
case "${2:-dry}" in
    probe) mode=dry; seconds=12;;
    dry) mode=dry;;
    --follow) mode=enabled;;
    *) exit 2;;
esac
case "$tag" in ''|?|[!a-z]*|*[!a-z0-9]*) exit 2;; esac
[ "$(printf %s "$tag" | wc -c)" -le 19 ]
for part in control vision cam pre; do [ ! -e "$tag-$part.log" ] || exit 3; done
[ ! -e "$tag.mute" ] && [ ! -e "$tag.camok" ] || exit 3
mkdir /tmp/r4t5/bench.lock || exit 4
trap 'rmdir /tmp/r4t5/bench.lock' EXIT
rm -f aim/quit
sha256sum -c aim/aim.sha256 > "$tag-pre.log"
echo 'e4f2271ed9de903164776e8dc73e4cd8370275a1026f40245fede7c5f4fc3835  /opt/rk3576-npu-demo/tennis-rk3576-heads-fp16.rknn' | sha256sum -c - >> "$tag-pre.log"
if [ "$mode" != dry ]; then
    ./guard_ready --drain >> "$tag-pre.log" 2>&1
    ./guard_ready --check-uninit >> "$tag-pre.log" 2>&1
fi
python3 -B -u aim/track.py control "$tag" "$mode" "$seconds" > "$tag-control.log" 2>&1 & worker=$!
capture(){
 tries=0
 until [ -s "$tag-vision.log" ] && grep -q '"kind":"vision_ready"' "$tag-vision.log"; do
  [ ! -e aim/quit ] || return 1
  if [ -s "$tag-vision.log" ] && grep -q 'Traceback' "$tag-vision.log"; then return 1; fi
  tries=$((tries+1))
  [ "$tries" -lt 45 ] || return 1
  sleep 0.5
 done
 /opt/ros2-loopback/lib/ld-linux-aarch64.so.1 --library-path /opt/rk3576-npu-demo:/opt/ros2-loopback/lib /tmp/r4t5/aim/detect camera "$seconds"
}
v=0; c=0
(capture && echo ok > "$tag.camok") 2>"$tag-cam.log" | python3 -B -u aim/track.py vision "$tag" "$mode" "$seconds" > "$tag-vision.log" 2>&1 || v=$?
[ -s "$tag.camok" ] || v=30
wait "$worker" || c=$?
echo RESULT "$tag" "$v" "$c"
tail -2 "$tag-vision.log"
grep -E '"kind":"(window|finish|usb_final)"' "$tag-control.log" || true
if [ "$v$c" != 00 ]; then tail -5 "$tag-control.log"; tail -4 "$tag-cam.log"; exit 5; fi
