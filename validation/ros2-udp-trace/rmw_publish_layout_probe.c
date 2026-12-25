#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>

typedef int (*publish_fn_t)(const void *, const void *, void *);
static publish_fn_t real_publish;
static int calls;

int rmw_publish(const void *publisher, const void *message, void *options) {
    if (!real_publish) real_publish = (publish_fn_t)dlsym(RTLD_NEXT, "rmw_publish");
    if (!real_publish) return 1;
    if (calls < 8) {
        uint64_t *w = (uint64_t *)message;
        fprintf(stderr, "RB_PUB_RAW n=%d", calls);
        for (int i = 0; i < 8; ++i) fprintf(stderr, " w%d=%llu", i, (unsigned long long)w[i]);
        fprintf(stderr, "\n");
        fflush(stderr);
    }
    ++calls;
    return real_publish(publisher, message, options);
}
