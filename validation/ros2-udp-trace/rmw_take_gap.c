#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>

// Low-overhead sequence-gap tracer for robot-worker.
// No clock call on the normal per-frame path; time is read only when a gap is
// detected. The message is std_msgs::msg::UInt8MultiArray: 32-byte layout,
// then vector/sequence (data pointer, size, capacity); Frame header has stream,
// generation, seq at offsets 0, 8, 16.
// Build: aarch64-linux-gnu-gcc -shared -fPIC -O2 -U_FORTIFY_SOURCE \
//   -D_FORTIFY_SOURCE=0 -o rmw_take_gap.so rmw_take_gap.c -ldl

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
    uint64_t count, gaps, first_seq, last_seq;
};
static struct sub_state subs[MAX_SUBS];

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
    int rc = real_take(sub, msg, taken, info, alloc);
    if (rc != 0 || !taken || !*taken || !msg) return rc;
    uint64_t *data_word = (uint64_t *)((char *)msg + 32);
    uint64_t data_ptr = data_word[0];
    uint64_t data_len = data_word[1];
    if (data_len < 64 || data_ptr < 4096) return rc;
    uint64_t seq = *(uint64_t *)((char *)data_ptr + 16);
    struct sub_state *s = state_for(sub);
    if (!s) return rc;
    if (!s->count) s->first_seq = seq;
    if (s->last_seq && seq > s->last_seq + 1) {
        uint64_t missing = seq - s->last_seq - 1;
        s->gaps += missing;
        fprintf(stderr,
                "RB_TAKE_GAP ns=%llu sub=%p seq=%llu last_seq=%llu missing=%llu\n",
                (unsigned long long)ns_now(), sub, (unsigned long long)seq,
                (unsigned long long)s->last_seq, (unsigned long long)missing);
        fflush(stderr);
    }
    if (seq > s->last_seq) s->last_seq = seq;
    ++s->count;
    return rc;
}

__attribute__((destructor)) static void dump_gap_trace(void) {
    for (int i = 0; i < MAX_SUBS; ++i) {
        if (subs[i].sub && subs[i].count) {
            fprintf(stderr,
                    "RB_TAKE_SUB sub=%p count=%llu first_seq=%llu last_seq=%llu gaps=%llu\n",
                    subs[i].sub, (unsigned long long)subs[i].count,
                    (unsigned long long)subs[i].first_seq,
                    (unsigned long long)subs[i].last_seq,
                    (unsigned long long)subs[i].gaps);
        }
    }
    fflush(stderr);
}
