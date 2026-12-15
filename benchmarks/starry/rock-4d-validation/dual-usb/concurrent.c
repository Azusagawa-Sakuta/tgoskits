/* ROCK 4D only. The worker invokes the stationary status reader with fixed arguments. */
#include <dirent.h>
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <libuvc/libuvc.h>
#include "frame.h"

struct address { unsigned bus, dev; };
struct topology { struct address cam, hub, esp; };
static atomic_int finished;

static void check(int ok, const char *where) {
    if (!ok) {
        fprintf(stderr, "DUAL_FAIL %s\n", where);
        exit(1);
    }
}

static long long ms(void) {
    struct timespec t;
    check(!clock_gettime(CLOCK_MONOTONIC, &t), "clock");
    return t.tv_sec * 1000LL + t.tv_nsec / 1000000;
}

static int present(struct address a) {
    char path[80];
    struct stat st;
    snprintf(path, sizeof path, "/dev/bus/usb/%03u/%03u", a.bus, a.dev);
    if (!stat(path, &st)) return 1;
    check(errno == ENOENT, "stat usbfs");
    return 0;
}

static struct topology scan(void) {
    struct topology result = {0};
    DIR *dir = opendir("/sys/bus/usb/devices");
    check(dir != NULL, "USB sysfs");
    struct dirent *ent;
    while ((ent = readdir(dir))) {
        struct address a;
        char extra, path[96];
        if (sscanf(ent->d_name, "%u-%u%c", &a.bus, &a.dev, &extra) != 2) continue;
        snprintf(path, sizeof path, "/sys/bus/usb/devices/%u-%u/descriptors", a.bus, a.dev);
        FILE *f = fopen(path, "rb");
        if (!f && errno == ENOENT) continue;
        check(f != NULL, "descriptor open");
        unsigned char d[18];
        size_t size = fread(d, 1, sizeof d, f);
        fclose(f);
        check(size == sizeof d && d[0] == sizeof d && d[1] == 1, "descriptor read");
        unsigned vid = d[8] + 256 * d[9], pid = d[10] + 256 * d[11];
        struct address *slot = NULL;
        if (vid == 0x1e45 && pid == 0x8022) slot = &result.cam;
        if (vid == 0x1a40 && pid == 0x0101) slot = &result.hub;
        if (vid == 0x303a && pid == 0x1001) slot = &result.esp;
        if (slot) {
            check(!slot->dev, "duplicate or stale USB device");
            *slot = a;
        }
    }
    closedir(dir);
    return result;
}

static int same(struct address a, struct address b) {
    return a.bus == b.bus && a.dev == b.dev;
}

static void event(const char *name, int i, struct topology t) {
    printf("DUAL %s %d %lld %u %u %u %u %u %u\n", name, i, ms(),
           t.cam.bus, t.cam.dev, t.hub.bus, t.hub.dev, t.esp.bus, t.esp.dev);
}

static struct topology wait_for(struct topology old, int attach) {
    long long limit = ms() + 20000;
    do {
        struct topology t = scan();
        check(same(t.cam, old.cam) && same(t.hub, old.hub) &&
              present(t.cam) && present(t.hub), "camera or hub moved");
        if (attach) {
            if (t.esp.dev && present(t.esp)) {
                check(t.esp.bus == old.hub.bus && !present(old.esp), "wrong bus or stale address");
                return t;
            }
        } else if (!t.esp.dev && !present(old.esp)) {
            return t;
        }
        usleep(50000);
    } while (ms() < limit);
    check(0, attach ? "enumeration timeout" : "removal timeout");
    return old;
}

static void *cycles(void *arg) {
    struct topology current = *(struct topology *)arg;
    for (int i = 0; i <= 3; ++i) {
        if (i) {
            event("UNPLUG", i, current);
            struct topology absent = wait_for(current, 0);
            event("REMOVED", i, absent);
            // Hold the disconnected window long enough to verify continued streaming.
            sleep(1);
            check(!scan().esp.dev && !present(current.esp), "early insertion");
            event("INSERT", i, absent);
            current = wait_for(current, 1);
            event("ENUM", i, current);
        }
        event("QUERY", i, current);
        check(system("./esp_status --get-status") == 0, "stationary CDC query");
        event("REPLY", i, current);
    }
    atomic_store(&finished, 1);
    return NULL;
}

#define UVC(call) do { uvc_error_t rc = (call); \
    if (rc != UVC_SUCCESS) { uvc_perror(rc, #call); exit(1); } } while (0)

int main(void) {
    setbuf(stdout, NULL);
    struct topology base = scan();
    check(base.cam.dev && base.hub.dev && base.esp.dev && base.cam.bus != base.hub.bus &&
          base.hub.bus == base.esp.bus && present(base.cam) && present(base.hub) &&
          present(base.esp), "expected separate camera bus and ESP on hub bus");
    FILE *log = fopen("frames.log", "wx");
    check(log != NULL, "use a new directory for frames.log");
    uvc_context_t *ctx;
    uvc_device_t *dev;
    uvc_device_handle_t *handle;
    uvc_stream_handle_t *stream;
    uvc_stream_ctrl_t ctrl = {0};
    tjhandle decoder = tjInitDecompress();
    check(decoder != NULL, "TurboJPEG");
    UVC(uvc_init(&ctx, NULL));
    UVC(uvc_find_device(ctx, &dev, 0x1e45, 0x8022, NULL));
    check(uvc_get_bus_number(dev) == base.cam.bus && uvc_get_device_address(dev) == base.cam.dev,
          "libuvc address");
    UVC(uvc_open(dev, &handle));
    UVC(uvc_get_stream_ctrl_format_size(handle, &ctrl, UVC_FRAME_FORMAT_MJPEG, WIDTH, HEIGHT, 30));
    UVC(uvc_stream_open_ctrl(handle, &stream, &ctrl));
    UVC(uvc_stream_start(stream, NULL, NULL, 0));
    static struct image frame, black;
    pthread_t worker;
    long long start = ms(), last = start;
    int tail = 0, count = 0;
    while (tail < SAMPLES) {
        int after_reply = atomic_load(&finished);
        uvc_frame_t *f = NULL;
        uvc_error_t rc = uvc_stream_get_frame(stream, &f, 100000);
        check(ms() - start < 150000 && ms() - last <= 1000, "stream or run timeout");
        if (rc == UVC_ERROR_TIMEOUT || (rc == UVC_SUCCESS && !f)) continue;
        UVC(rc);
        check(f->frame_format == UVC_FRAME_FORMAT_MJPEG && f->width == WIDTH &&
              f->height == HEIGHT && decode(decoder, f->data, f->data_bytes, &frame),
              "invalid MJPEG");
        last = ms();
        struct stats s = measure(&frame, &black);
        fprintf(log, "%u %lld %u\n", f->sequence, last, s.sum[0] + s.sum[1] + s.sum[2]);
        if (++count == SAMPLES)
            check(!pthread_create(&worker, NULL, cycles, &base), "start worker");
        if (after_reply) ++tail;
    }
    check(!pthread_join(worker, NULL), "join worker");
    UVC(uvc_stream_stop(stream));
    uvc_stream_close(stream);
    uvc_close(handle);
    uvc_unref_device(dev);
    uvc_exit(ctx);
    tjDestroy(decoder);
    check(!ferror(log) && !fclose(log), "frame log");
    printf("DUAL_DONE %d\n", count);
    return 0;
}
