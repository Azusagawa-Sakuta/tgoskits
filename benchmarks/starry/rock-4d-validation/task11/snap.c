/* Capture the first complete MJPEG frame via libuvc, with no video node dependency. */
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include "jpeg_check.h"
#include <libuvc/libuvc.h>

static long long ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static int arg(const char *s, int base, int max) {
    char *end;
    long n = strtol(s, &end, base);
    if (*end || n <= 0 || n > max) {
        fprintf(stderr, "Invalid argument %s\n", s);
        exit(2);
    }
    return (int)n;
}

#define RUN(name, expr) do { \
    printf("step=%s\n", name); \
    uvc_error_t ret = (expr); \
    if (ret != UVC_SUCCESS) { uvc_perror(ret, name); goto cleanup; } \
} while (0)

int main(int argc, char **argv) {
    if (argc != 7) {
        fprintf(stderr, "usage: %s VID PID WIDTH HEIGHT FPS output.jpg\n", argv[0]);
        return 2;
    }
    int vid = arg(argv[1], 16, 65535), pid = arg(argv[2], 16, 65535);
    int w = arg(argv[3], 10, 8192), h = arg(argv[4], 10, 8192), fps = arg(argv[5], 10, 240);
    const char *path = argv[6];
    uvc_context_t *ctx = NULL;
    uvc_device_t *dev = NULL;
    uvc_device_handle_t *handle = NULL;
    uvc_device_descriptor_t *desc = NULL;
    uvc_stream_handle_t *stream = NULL;
    uvc_stream_ctrl_t ctrl = {0};
    int result = 1, active = 0;
    long long start = ms();
    setvbuf(stdout, NULL, _IONBF, 0);
    alarm(32);
    printf("request=%04x:%04x MJPEG %dx%d %d fps\n", vid,pid,w,h,fps);
    RUN("init", uvc_init(&ctx, NULL));
    RUN("find", uvc_find_device(ctx, &dev, vid, pid, NULL));
    RUN("describe", uvc_get_device_descriptor(dev, &desc));
    printf("bus=%u device=%u VID:PID=%04x:%04x manufacturer=%s product=%s\n",
           uvc_get_bus_number(dev), uvc_get_device_address(dev),
           desc->idVendor, desc->idProduct, desc->manufacturer ? desc->manufacturer : "?",
           desc->product ? desc->product : "?");
    RUN("open", uvc_open(dev, &handle));
    RUN("probe", uvc_get_stream_ctrl_format_size(handle, &ctrl, UVC_FRAME_FORMAT_MJPEG, w, h, fps));
    printf("stream_if=%u format=%u frame=%u interval_100ns=%u max_payload=%u max_frame=%u\n",
           ctrl.bInterfaceNumber,ctrl.bFormatIndex,ctrl.bFrameIndex,ctrl.dwFrameInterval,
           ctrl.dwMaxPayloadTransferSize,ctrl.dwMaxVideoFrameSize);
    RUN("commit", uvc_stream_open_ctrl(handle, &stream, &ctrl));
    RUN("start", uvc_stream_start(stream, NULL, NULL, 0));
    active = 1;
    long long streaming = ms();
    for (int attempt=0; attempt<45 && ms()-streaming<12000; ++attempt) {
        uvc_frame_t *f = NULL;
        uvc_error_t ret = uvc_stream_get_frame(stream, &f, 2000000);
        if (ret == UVC_ERROR_TIMEOUT) { puts("waiting for a frame"); continue; }
        if (ret != UVC_SUCCESS) { uvc_perror(ret, "get-frame"); goto cleanup; }
        if (!f || !f->data) continue;
        const uint8_t *p = f->data;
        size_t n = f->data_bytes;
        if ((int)f->width != w || (int)f->height != h || f->frame_format != UVC_FRAME_FORMAT_MJPEG ||
            n < 4 || p[0] != 0xff || p[1] != 0xd8) {
            printf("reject sequence=%u bytes=%zu\n", f->sequence, n);
            continue;
        }
        while (n>3 && (p[n-2]!=0xff || p[n-1]!=0xd9)) --n;
        if (!valid_mjpeg(p, n, w, h)) {
            fprintf(stderr, "invalid JPEG or dimensions, sequence=%u\n", f->sequence);
            goto cleanup;
        }
        long long now = ms();
        FILE *fp = fopen(path, "wbx");
        if (!fp) { perror(path); goto cleanup; }
        size_t count = fwrite(p, 1, n, fp);
        if (fclose(fp) != 0 || count != n) { perror("write"); unlink(path); goto cleanup; }
        printf("FRAME file=%s sequence=%u format=MJPEG size=%ux%u bytes=%zu since_open_ms=%lld since_stream_ms=%lld\n",
               path,f->sequence,f->width,f->height,n,now-start,now-streaming);
        result = 0;
        break;
    }
cleanup:
    if (active) {
        puts("step=stop");
        uvc_error_t ret = uvc_stream_stop(stream);
        if (ret != UVC_SUCCESS) { uvc_perror(ret,"stop"); result=1; }
    }
    puts("step=release");
    if (stream) uvc_stream_close(stream);
    if (handle) uvc_close(handle);
    if (desc) uvc_free_device_descriptor(desc);
    if (dev) uvc_unref_device(dev);
    if (ctx) uvc_exit(ctx);
    alarm(0);
    puts(result == 0 ? "UVC_SNAP_OK" : "UVC_SNAP_FAIL");
    return result;
}
