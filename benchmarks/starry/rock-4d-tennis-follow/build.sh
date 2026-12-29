#!/usr/bin/env bash
set -euo pipefail
srcdir=$(cd "$(dirname "$0")" && pwd)
UV=${UV:-$(echo "$HOME"/.cargo/registry/src/*/norm-uvc-src-0.3.0-nc)}
US=${US:-$(echo "$HOME"/.cargo/registry/src/*/libusb1-sys-0.7.0)}
cc=aarch64-linux-gnu-gcc
flags=()
jpeg=${JPEG_DIR:-"$srcdir/../orangepi-5-plus-uvc-rknn/rknn-yolov8-image/3rdparty/jpeg_turbo"}
api=${RKNN_INCLUDE:?set RKNN_INCLUDE to the RKNN 2.3.2 include directory}
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
mkdir -p libuvc
usb="$US/libusb/libusb"
uvc="$UV/source"
cp "$uvc/include/utlist.h" libuvc/
sed -e 's/@libuvc_VERSION_MAJOR@/0/g' -e 's/@libuvc_VERSION_MINOR@/0/g' -e 's/@libuvc_VERSION_PATCH@/6/g' -e 's/@libuvc_VERSION@/0.0.6/g' -e '/^#cmakedefine/d' "$uvc/include/libuvc/libuvc_config.h.in" > libuvc/libuvc_config.h
cat >config.h <<'EOF'
#define PRINTF_FORMAT(a,b) __attribute__((format(printf,a,b)))
#define ENABLE_LOGGING 1
#define OS_LINUX 1
#define HAVE_ASM_TYPES_H 1
#define HAVE_TIMERFD 1
#define HAVE_EVENTFD 1
#define HAVE_SYS_TIME_H 1
#define HAVE_NFDS_T 1
#define PLATFORM_POSIX 1
#define HAVE_CLOCK_GETTIME 1
#define DEFAULT_VISIBILITY __attribute__((visibility("default")))
EOF
# The board's Jammy libc predates the C23 scanf/strtol entry points.
cat >compat.h <<'EOF'
#include <features.h>
#undef __GLIBC_USE_C23_STRTOL
#define __GLIBC_USE_C23_STRTOL 0
EOF
common=(-include compat.h "${flags[@]}" -std=gnu11 -Os -D_GNU_SOURCE -I. -I"$usb" -I"$uvc/include" -I"$uvc/include/libuvc" -pthread -ffunction-sections -fdata-sections)
"$cc" "${common[@]}" -c "$usb"/{core,descriptor,hotplug,io,strerror,sync}.c "$usb"/os/{linux_netlink,linux_usbfs,events_posix,threads_posix}.c "$uvc"/src/{ctrl,ctrl-gen,device,diag,frame,init,stream,misc}.c
"$cc" "${common[@]}" -O2 -Wall -Wextra -Werror -I"$api" -I"$jpeg/include" -Wl,--gc-sections -o "$srcdir/aim/detect" -s "$srcdir/aim/detect.c" ./*.o "$jpeg/Linux/aarch64/libturbojpeg.a" -lm -ldl
if readelf -Ws "$srcdir/aim/detect" | grep -E "@GLIBC_2\.(3[6-9]|[4-9][0-9])" ; then exit 1; fi
readelf -d "$srcdir/aim/detect" | grep NEEDED
sha256sum "$srcdir/aim/detect"

cd "$srcdir"
"$cc" -O2 -Wall -Wextra -Werror -I. -shared -fPIC -fvisibility=hidden aim/drive.c -o aim/libdrive.so
"$cc" -static -O2 -s -Wall -Wextra -Werror guard_ready.c -o guard_ready
aarch64-linux-gnu-nm -D --defined-only aim/libdrive.so | grep ' T '
python3 -B aim/pack.py
sha256sum -c aim/aim.sha256
