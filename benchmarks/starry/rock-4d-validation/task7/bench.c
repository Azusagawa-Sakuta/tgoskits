/* Keep strtol on the pre-C23 ABI supported by the board's glibc. */
#define _DEFAULT_SOURCE 1
#include <dlfcn.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <string.h>
#include <sys/syscall.h>
#include <time.h>
#include "gem.h"
#include "rknn_api.h"

#define DEMO "/opt/rk3576-npu-demo/"
#define NS 1000000000ULL
typedef unsigned long long U;

static U now(void)
{
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t))
        die("clock_gettime");
    return (U)t.tv_sec * NS + t.tv_nsec;
}

static void nap(long nanos)
{
    struct timespec t = {.tv_nsec = nanos};
    nanosleep(&t, NULL);
}

static long kib(const char *path, const char *label)
{
    FILE *f = fopen(path, "r");
    if (!f)
        die(path);
    char line[256];
    long value = -1;
    while (fgets(line, sizeof(line), f)) {
        if (!strncmp(line, label, strlen(label))) {
            value = strtol(line + strlen(label), NULL, 10);
            break;
        }
    }
    fclose(f);
    if (value < 0) {
        fprintf(stderr, "%s missing %s\n", path, label);
        exit(1);
    }
    return value;
}

static void memory(void)
{
    long rss = kib("/proc/self/status", "VmRSS:");
    long available = kib("/proc/meminfo", "MemAvailable:");
    printf("MEM %llu %ld %ld\n", now(), rss, available);
}

/* READ_NPU_STATS is a per-process monitor in #43. Bypass the interceptor.
 * Reading an existing monitor does not retry deferred GEM destruction. */
typedef uint64_t Stats[29];
#define READ_NPU_STATS _IOR('N', 0x71, Stats)
_Static_assert(READ_NPU_STATS == 0x80e84e71, "check card1 monitor ABI");

static int monitor;
static void snapshot(const char *phase)
{
    Stats s;
    if (syscall(SYS_ioctl, monitor, READ_NPU_STATS, s))
        die("READ_NPU_STATS (#43 and CAP_SYS_RAWIO required)");
    printf("STATS %s", phase);
    for (int i = 0; i < 29; ++i)
        printf(" %llu", (U)s[i]);
    putchar('\n');
    if (s[15])
        fprintf(stderr, "Quarantined: retain DMA accounting separately\n");
}

/* An independent open owns a single unexported GEM. Coordinate a last close
 * with the first measured submit. Only a device trace can prove a busy close. */
static pthread_t closer;
static int trigger[2], victim;
static U close_start, close_end;
static atomic_int probe; /* 0 off, 1 armed, 2 observing, 3 sampled */
static atomic_uint extra_calls;

static void *close_gem(void *unused)
{
    (void)unused;
    char byte;
    if (read(trigger[0], &byte, 1) != 1)
        die("close trigger");
    /* The trigger precedes ioctl entry. Give the submitter time to reach
     * the start register. Only the independent device trace can establish
     * that the last close actually fell inside the observed interval. */
    U earliest = now() + 500000ULL;
    while (now() < earliest)
        atomic_signal_fence(memory_order_acq_rel);
    close_start = now();
    checked_close(victim);
    close_end = now();
    return NULL;
}

static void arm_close(void)
{
    victim = card();
    allocate(victim, 8 * 1024 * 1024);
    if (pipe(trigger))
        die("pipe");
    int rc = pthread_create(&closer, NULL, close_gem, NULL);
    if (rc) {
        errno = rc;
        die("pthread_create");
    }
    atomic_store(&probe, 1);
}

static atomic_uint submits, wrong_mask;
static atomic_ullong hardware_us;
static unsigned expected_mask;

/* Observe the successful RknpuSubmit copy-back. No errno-based retries.
 * Synchronous RKNN completion bounds the counters for each frame. */
int ioctl(int fd, unsigned long req, ...)
{
    va_list ap;
    va_start(ap, req);
    void *arg = va_arg(ap, void *);
    va_end(ap);
    int submit = req == _IOWR('d', 0x41, unsigned char[104]) && arg;
    int armed = 1;
    int observe = submit && atomic_compare_exchange_strong(&probe, &armed, 2);
    U start = 0;
    if (observe) {
        memory();
        if (write(trigger[1], "x", 1) != 1)
            die("wake closer");
        start = now();
    } else if (atomic_load(&probe) == 2 && _IOC_TYPE(req) == 'd') {
        atomic_fetch_add(&extra_calls, 1);
    }
    int rc = (int)syscall(SYS_ioctl, fd, req, arg);
    int saved = errno;
    if (observe) {
        U end = now();
        if (pthread_join(closer, NULL))
            exit(1);
        /* Block the caller's next request through the observation window.
         * The deadline bounds sampling, it is not evidence of reclamation. */
        snapshot("close");
        memory();
        for (int i = 0; i < 10; ++i)
            nap(100000000);
        memory();
        printf("CLOSE %llu %llu %llu %llu %llu %u\n",
               start, close_start, close_end, end, now(), atomic_load(&extra_calls));
        atomic_store(&probe, 3);
    }
    if (submit && !rc) {
        int64_t elapsed;
        uint32_t mask;
        memcpy(&elapsed, (char *)arg + 48, sizeof(elapsed));
        memcpy(&mask, (char *)arg + 56, sizeof(mask));
        if (elapsed < 0 || mask != expected_mask)
            atomic_fetch_add(&wrong_mask, 1);
        else
            atomic_fetch_add(&hardware_us, (U)elapsed);
        atomic_fetch_add(&submits, 1);
    }
    errno = saved;
    return rc;
}

static void rendezvous(const char *self, const char *peer, const char *phase)
{
    char path[128];
    snprintf(path, sizeof(path), "%s.%s", self, phase);
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd < 0)
        die(path);
    checked_close(fd);
    snprintf(path, sizeof(path), "%s.%s", peer, phase);
    U limit = now() + 90 * NS;
    while (access(path, F_OK)) {
        if (errno != ENOENT || now() >= limit)
            die(path);
        nap(1000000);
    }
}

static unsigned char *read_all(const char *path, size_t *n)
{
    FILE *f = fopen(path, "rb");
    if (!f || fseek(f, 0, SEEK_END))
        die(path);
    long sz = ftell(f);
    if (sz <= 0 || sz > 100000000)
        exit(1);
    rewind(f);
    unsigned char *b = malloc(sz);
    if (!b || fread(b, 1, sz, f) != (size_t)sz || fclose(f))
        die(path);
    *n = sz;
    return b;
}

#define SYM(fn) __typeof__(&rknn_##fn) fn = dlsym(lib, "rknn_" #fn); \
    if (!fn) { fprintf(stderr, "%s\n", dlerror()); return 1; }
#define RUN(x) do { int rc = (x); if (rc) { \
    fprintf(stderr, "FAIL %s rc=%d err=%d\n", #x, rc, errno); \
    fail = 1; goto done; } } while (0)

int main(int argc, char **v)
{
    if (argc != 7) {
        fprintf(stderr, "bench A|B mask count_or_seconds tag peer|- ref|run|soak|close\n");
        return 1;
    }
    int a = !strcmp(v[1], "A"), pair = strcmp(v[5], "-") != 0;
    int create = !strcmp(v[6], "ref"), soak = !strcmp(v[6], "soak");
    int busy = !strcmp(v[6], "close");
    char *endptr;
    long n = strtol(v[3], &endptr, 10);
    if (*endptr || n < 1 || n > 86400 || (!a && strcmp(v[1], "B")) ||
        (strcmp(v[2], "1") && strcmp(v[2], "2")) ||
        strlen(v[4]) > 100 || strlen(v[5]) > 100 ||
        (!create && !soak && !busy && strcmp(v[6], "run")))
        return 1;
    expected_mask = v[2][0] - '0';
    setvbuf(stdout, NULL, _IOLBF, 0);
    printf("META %s %d %s %u %ld %s\n", v[4], getpid(), v[1], expected_mask, n, v[6]);

    monitor = card();
    snapshot("open");
    void *lib = dlopen(DEMO "librknnrt.so", RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        fprintf(stderr, "%s\n", dlerror());
        return 1;
    }
    SYM(init);
    SYM(query);
    SYM(set_core_mask);
    SYM(inputs_set);
    SYM(run);
    SYM(outputs_get);
    SYM(outputs_release);
    SYM(destroy);

    int fail = 0, mismatch = 0, count = 0;
    rknn_context ctx = 0;
    size_t size = 0;
    unsigned char *model = read_all(a ? DEMO "tennis-rk3576-heads-fp16.rknn"
                                      : "mobile.rknn", &size);
    RUN(init(&ctx, model, size, 0, NULL));
    RUN(set_core_mask(ctx, (rknn_core_mask)expected_mask));
    rknn_sdk_version sdk = {0};
    RUN(query(ctx, RKNN_QUERY_SDK_VERSION, &sdk, sizeof sdk));
    printf("VERSION runtime=%s driver=%s\n", sdk.api_version, sdk.drv_version);
    rknn_input_output_num io = {0};
    RUN(query(ctx, RKNN_QUERY_IN_OUT_NUM, &io, sizeof io));
    if (io.n_input != 1 || io.n_output == 0 || io.n_output > 8)
        return 1;
    rknn_tensor_attr attr = {0};
    RUN(query(ctx, RKNN_QUERY_INPUT_ATTR, &attr, sizeof attr));
    unsigned w = a ? 640 : 224;
    if (attr.n_elems != w * w * 3)
        return 1;
    unsigned char *src = read_all(DEMO "input.ppm", &size);
    if (size != 640 * 640 * 3 + 15 || memcmp(src, "P6\n640 640\n255\n", 15))
        return 1;
    unsigned char *rgb = malloc(w * w * 3);
    if (!rgb)
        die("RGB");
    for (unsigned y = 0; y < w; ++y)
        for (unsigned x = 0; x < w; ++x)
            memcpy(rgb + 3 * (y * w + x), src + 15 + 3 * ((y * 640 / w) * 640 + x * 640 / w), 3);
    rknn_input in = {.index = 0, .buf = rgb, .size = w * w * 3,
                     .type = RKNN_TENSOR_UINT8, .fmt = RKNN_TENSOR_NHWC};
    const char *refname = a ? "A.ref" : "B.ref";
    size_t refsize = 0;
    unsigned char *ref = create ? NULL : read_all(refname, &refsize);
    U deadline = 0, next_sample = 0, last_end = 0;
    for (int k = -2; ; k++) {
        if (!k) {
            if (pair)
                rendezvous(v[4], v[5], "ready");
            if (busy)
                arm_close();
            snapshot("begin");
        }
        // Judge a soak against the previous frame's measured completion, not
        // the next loop's clock. printf/scheduling overhead after the final
        // frame must not hide a sub-deadline measurement window.
        if (k > 0 && (soak ? last_end >= deadline : k >= n))
            break;
        if (k >= 0 && now() >= next_sample) {
            memory();
            next_sample = now() + 10 * NS;
        }
        atomic_store(&submits, 0);
        atomic_store(&wrong_mask, 0);
        atomic_store(&hardware_us, 0);
        rknn_output out[8] = {0};
        for (unsigned j = 0; j < io.n_output; ++j)
            out[j].index = j;
        rknn_run_extend opt = {.timeout_ms = 10000};
        U start = now();
        if (!k)
            deadline = start + n * NS;
        RUN(inputs_set(ctx, 1, &in));
        U run_start = now();
        RUN(run(ctx, &opt));
        U run_end = now();
        RUN(outputs_get(ctx, io.n_output, out, NULL));
        U end = now();
        last_end = end;
        size_t total = 0;
        for (unsigned j = 0; j < io.n_output; ++j) {
            if (!out[j].buf || !out[j].size)
                return 1;
            total += out[j].size;
        }
        if (!ref) {
            FILE *f = fopen(refname, "wbx");
            if (!f)
                die(refname);
            for (unsigned j = 0; j < io.n_output; ++j)
                if (fwrite(out[j].buf, 1, out[j].size, f) != out[j].size)
                    die(refname);
            if (fclose(f))
                die(refname);
            ref = read_all(refname, &refsize);
        }
        int same = total == refsize;
        size_t offset = 0;
        for (unsigned j = 0; j < io.n_output && same; ++j) {
            same = !memcmp(ref + offset, out[j].buf, out[j].size);
            offset += out[j].size;
        }
        mismatch += !same;
        RUN(outputs_release(ctx, io.n_output, out));
        printf("R %d %llu %llu %llu %llu %zu %d %u %llu\n", k, start, run_start, run_end,
               end, total, same, atomic_load(&submits), atomic_load(&hardware_us));
        if (!atomic_load(&submits) || atomic_load(&wrong_mask)) {
            fprintf(stderr, "missing submit, invalid duration or unexpected core mask\n");
            fail = 1;
            break;
        }
        count += k >= 0;
    }
done:
    snapshot("end");
    memory();
    if (busy && (atomic_load(&probe) != 3 || atomic_load(&extra_calls)))
        fail = 1;
    if (pair && !fail)
        rendezvous(v[4], v[5], "done");
    if (ctx && destroy(ctx))
        fail = 1;
    checked_close(monitor);
    printf("END %d %d %d\n", fail, mismatch, count);
    return fail || mismatch || ferror(stdout);
}
