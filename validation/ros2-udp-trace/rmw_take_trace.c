#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

// Lightweight optional trace for robot-worker.
// Build: aarch64-linux-gnu-gcc -shared -fPIC -O2 -o rmw_take_trace.so rmw_take_trace.c -ldl
// Run:   LD_PRELOAD=/root/rmw_take_trace.so ./robot-worker ...
// The message is std_msgs::msg::UInt8MultiArray: layout (32 bytes) followed by
// a libstdc++ vector/rosidl sequence (pointer, length, capacity).

typedef int (*take_fn_t)(const void *, void *, bool *, void *, void *);
static take_fn_t real_take;
static uint64_t ns_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

#define MAX_SUBS 16
struct sub_state {
    const void *sub;
    uint64_t count, gaps, first_seq, last_seq, first_ns, last_ns;
    uint64_t slow_calls, max_call_ns;
};
static struct sub_state subs[MAX_SUBS];
static uint64_t total_calls, total_taken, total_slow;

static struct sub_state *state_for(const void *sub) {
    struct sub_state *free_slot = 0;
    for (int i = 0; i < MAX_SUBS; ++i) {
        if (subs[i].sub == sub) return &subs[i];
        if (!subs[i].sub && !free_slot) free_slot = &subs[i];
    }
    if (free_slot) {
        free_slot->sub = sub;
        return free_slot;
    }
    return 0;
}

int rmw_take_with_info(const void *sub, void *msg, bool *taken, void *info, void *alloc) {
    if (!real_take) real_take = (take_fn_t)dlsym(RTLD_NEXT, "rmw_take_with_info");
    if (!real_take) return 1;
    uint64_t before = ns_now();
    int rc = real_take(sub, msg, taken, info, alloc);
    uint64_t elapsed = ns_now() - before;
    ++total_calls;
    if (rc != 0 || !taken || !*taken) return rc;
    ++total_taken;
    struct sub_state *s = state_for(sub);
    if (!s) return rc;
    if (elapsed > s->max_call_ns) s->max_call_ns = elapsed;
    if (elapsed >= 1000000ull) {
        ++s->slow_calls;
        ++total_slow;
    }
    if (!msg) return rc;
    uint64_t *data_word = (uint64_t *)((char *)msg + 32);
    uint64_t data_ptr = data_word[0];
    uint64_t data_len = data_word[1];
    if (data_len < 64 || data_ptr < 4096) return rc;
    uint64_t seq = *(uint64_t *)((char *)data_ptr + 16);
    uint64_t now = ns_now();
    if (!s->first_ns) { s->first_ns = now; s->first_seq = seq; }
    if (s->last_seq && seq > s->last_seq + 1) {
        uint64_t missing = seq - s->last_seq - 1;
        s->gaps += missing;
        fprintf(stderr, "RB_TAKE_GAP ns=%llu seq=%llu last_seq=%llu missing=%llu sub=%p\n",
                (unsigned long long)now, (unsigned long long)seq,
                (unsigned long long)s->last_seq, (unsigned long long)missing, sub);
        fflush(stderr);
    }
    if (seq > s->last_seq) s->last_seq = seq;
    s->last_ns = now;
    ++s->count;
    return rc;
}

__attribute__((destructor)) static void dump_take_trace(void) {
    fprintf(stderr,
            "RB_TAKE_SUM calls=%llu taken=%llu slow=%llu\n",
            (unsigned long long)total_calls, (unsigned long long)total_taken,
            (unsigned long long)total_slow);
    for (int i = 0; i < MAX_SUBS; ++i) {
        if (subs[i].sub && subs[i].count) {
            fprintf(stderr,
                    "RB_TAKE_SUB sub=%p count=%llu first_seq=%llu last_seq=%llu gaps=%llu max_call_us=%llu slow=%llu first_ns=%llu last_ns=%llu\n",
                    subs[i].sub, (unsigned long long)subs[i].count,
                    (unsigned long long)subs[i].first_seq, (unsigned long long)subs[i].last_seq,
                    (unsigned long long)subs[i].gaps,
                    (unsigned long long)(subs[i].max_call_ns / 1000),
                    (unsigned long long)subs[i].slow_calls,
                    (unsigned long long)subs[i].first_ns, (unsigned long long)subs[i].last_ns);
        }
    }
    fflush(stderr);
}
