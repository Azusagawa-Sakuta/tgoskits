#!/bin/sh
# Usage: cd board && sh run.sh h1
set -u
out=$1
case "$out" in ''|*[!A-Za-z0-9_-]*|-*) exit 2;; esac
bin=$PWD
root=$bin/$out
demo=/opt/rk3576-npu-demo
lib=/opt/ros2-loopback/lib
ld=$lib/ld-linux-aarch64.so.1
[ ! -e "$out.tar.gz" ] && [ ! -e "$out.tar" ] && mkdir "$out" || exit 2
sha256sum -c SHA256SUMS || exit 2
cp SHA256SUMS sources.txt "$root/" || exit 2
chmod +x hold capture || exit 2
cd "$root" || exit 2
launch() {
    if [ -x "$ld" ]; then
        timeout 30 "$ld" --library-path "$demo:$lib" "$bin/hold" "$@"
    else
        LD_LIBRARY_PATH="$demo:$lib" timeout 30 "$bin/hold" "$@"
    fi
}
run_case() {
    sha256sum "$demo/tennis-rk3576-heads-fp16.rknn" "$demo/input.ppm" \
        "$demo/librknnrt.so" "$bin/hold" "$bin/capture" >inputs.sha256 || return 1
    launch A 1 1 refa - ref >refa.log 2>&1 || return 1
    sha256sum A.ref >>inputs.sha256 || return 1
    timeout 15 "$bin/capture" start >start.log 2>&1 || return 1
    status=0
    launch A 1 1 hold - close >hold.log 2>&1 || status=$?
    timeout 60 "$bin/capture" dump >hold.raw 2>dump.log || return 1
    sha256sum -c inputs.sha256 >checked.log 2>&1 || return 1
    return "$status"
}
{ uname -a; id; ls -l /dev/dri/card1 "$ld"; } >environment.txt 2>&1
result=0
run_case || result=$?
for log in refa.log hold.log; do
    if [ -f "$log" ]; then
        grep -E '^(MAPPED|UNMAPPED|CLOSE|END|FAIL|Quarantined)' "$log"
        if [ "$result" -ne 0 ]; then tail -n 3 "$log"; fi
    fi
done
printf '%s\n' "$result" >status.txt
set -- *.txt SHA256SUMS
for f in *.log *.raw inputs.sha256; do
    if [ -f "$f" ]; then set -- "$@" "$f"; fi
done
sha256sum "$@" >receipt.sha256 || exit 2
if tar -czf "$root.tar.gz" receipt.sha256 "$@"; then
    archive=$root.tar.gz
else
    tar -cf "$root.tar" receipt.sha256 "$@" || exit 2
    archive=$root.tar
fi
wc -c "$archive"
sha256sum "$archive"
echo "HOLD7 FINISH $out rc=$result"
exit "$result"
