#!/bin/sh
# Usage: sh trace/build-hold.sh /path/to/rknn/include /new/staging/directory
set -eu
test "$#" = 2
trace=$(cd "$(dirname "$0")" && pwd)
sdk=$(cd "$1" && pwd)
mkdir "$2"
dest=$(cd "$2" && pwd)
work=$(mktemp -d)
cp "$trace/../bench.c" "$trace/../gem.h" "$work/"
cd "$work"
git apply --check --whitespace=error "$trace/hold.patch"
git apply "$trace/hold.patch"
build() {
    aarch64-linux-gnu-gcc -O2 -std=gnu11 -Wall -Wextra -Werror -Wl,--build-id=sha1 -s "$@"
}
build -rdynamic -I"$sdk" bench.c -ldl -pthread -o "$dest/hold"
build -static "$trace/capture.c" -o "$dest/capture"
cp "$trace/run-hold.sh" "$dest/run.sh"
sha256sum "$trace/hold.patch" bench.c gem.h "$trace/capture.c" \
  "$sdk/rknn_api.h" "$trace/trace.patch" > "$dest/sources.txt"
cd "$dest"
sha256sum hold capture run.sh sources.txt > SHA256SUMS
printf 'Patched copies are in %s\n' "$work"
