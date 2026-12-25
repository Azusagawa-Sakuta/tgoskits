#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>

// Low-overhead camera-publish timestamp trace.
// Reports camera publish start-to-start intervals <25ms (possible burst) and
// publish call durations >50ms. Only messages whose data length is 2764800
// bytes are recorded (the mixed-workload camera frame).

typedef int (*publish_fn_t)(const void *, const void *, void *);
static publish_fn_t real_publish;

static uint64_t ns_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

#define MAX_EVENTS 8192
struct event {
    uint64_t ns, dt_ns, dur_ns;
};
static struct event bursts[MAX_EVENTS];
static struct event slows[MAX_EVENTS];
static int burst_count, slow_count;
static uint64_t count, first_ns, last_ns, min_dt, max_dt, last_dur, max_dur;
static uint64_t short_total, long_total;

int rmw_publish(const void *publisher, const void *message, void *options) {
    if (!real_publish) real_publish = (publish_fn_t)dlsym(RTLD_NEXT, "rmw_publish");
    if (!real_publish) return 1;
    // libstdc++ std::vector is {begin, finish, end_of_storage}; the payload
    // length is finish - begin, not the second word.
    uint64_t *data_word = (uint64_t *)((char *)message + 32);
    uint64_t data_len = data_word[1] - data_word[0];
    if (data_len != 2764800ull) return real_publish(publisher, message, options);

    uint64_t t0 = ns_now();
    int rc = real_publish(publisher, message, options);
    uint64_t t1 = ns_now();
    uint64_t dur = t1 - t0;
    if (!count) first_ns = t0;
    if (last_ns) {
        uint64_t dt = t0 - last_ns;
        if (!min_dt || dt < min_dt) min_dt = dt;
        if (dt > max_dt) max_dt = dt;
        if (dt < 25000000ull) {
            ++short_total;
            if (burst_count < MAX_EVENTS) bursts[burst_count++] = (struct event){t0, dt, dur};
        }
    }
    if (dur > 50000000ull) {
        ++long_total;
        if (slow_count < MAX_EVENTS) slows[slow_count++] = (struct event){t0, 0, dur};
    }
    if (dur > max_dur) max_dur = dur;
    last_dur = dur;
    last_ns = t0;
    ++count;
    return rc;
}

__attribute__((destructor)) static void dump_publish_trace(void) {
    if (!count) return;
    fprintf(stderr,
            "RB_PUB_SUM count=%llu first_ns=%llu last_ns=%llu min_dt_us=%llu max_dt_us=%llu "
            "short<25ms=%llu long>50ms=%llu max_dur_us=%llu last_dur_us=%llu\n",
            (unsigned long long)count, (unsigned long long)first_ns, (unsigned long long)last_ns,
            (unsigned long long)(min_dt / 1000), (unsigned long long)(max_dt / 1000),
            (unsigned long long)short_total, (unsigned long long)long_total,
            (unsigned long long)(max_dur / 1000), (unsigned long long)(last_dur / 1000));
    for (int i = 0; i < burst_count; ++i) {
        fprintf(stderr, "RB_PUB_BURST ns=%llu dt_us=%llu dur_us=%llu\n",
                (unsigned long long)bursts[i].ns,
                (unsigned long long)(bursts[i].dt_ns / 1000),
                (unsigned long long)(bursts[i].dur_ns / 1000));
    }
    for (int i = 0; i < slow_count; ++i) {
        fprintf(stderr, "RB_PUB_SLOW ns=%llu dur_us=%llu\n",
                (unsigned long long)slows[i].ns, (unsigned long long)(slows[i].dur_ns / 1000));
    }
    fflush(stderr);
}
