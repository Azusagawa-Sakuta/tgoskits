/* Board half of the direct Ethernet UDP test. */
#define _POSIX_C_SOURCE 200809L
#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

enum {
    FIRST_US = 5000000,
    TRANSFER_US = 3000000,
    TAIL_US = 250000,
    STREAM_SECONDS = 30,
    STREAM_SIZE = 1200,
    STREAM_INTERVAL_US = STREAM_SIZE * 8 / 50, /* 50 Mbps */
    STREAM_US = STREAM_SECONDS * 1000000,
    STREAM_COUNT = STREAM_US / STREAM_INTERVAL_US,
};

struct profile {
    const char *name;
    unsigned count, size, interval_us;
    int timed;
};

static const struct profile profiles[] = {
    {"standard", 256, 1024, 3000, 0},
    {"small", 100, 512, 3000, 0},
    {"throughput", STREAM_COUNT, STREAM_SIZE, STREAM_INTERVAL_US, 1},
};

struct stats {
    unsigned rx, tx, dup, bad, late;
};

static int64_t now_us(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) < 0) {
        perror("clock_gettime");
        exit(2);
    }
    return (int64_t)ts.tv_sec * 1000000 + ts.tv_nsec / 1000;
}

static void packet(unsigned char *buf, unsigned size, unsigned seq, unsigned dir)
{
    uint32_t id = htonl(seq);
    memcpy(buf, &id, sizeof(id));
    for (unsigned j = 4; j < size; j++)
        buf[j] = (j * 13 + seq * 7 + dir) & 255;
}

static int receive_packets(int fd, const struct profile *p, struct stats *s)
{
    struct pollfd pfd = {.fd = fd, .events = POLLIN};
    unsigned char buf[STREAM_SIZE + 1], expected[STREAM_SIZE];
    static unsigned char seen[STREAM_COUNT];
    int64_t start = 0, deadline = now_us() + FIRST_US;

    for (;;) {
        int64_t remaining = deadline - now_us();
        if (remaining <= 0)
            break;
        int ready = poll(&pfd, 1, (int)((remaining + 999) / 1000));
        if (ready < 0) {
            if (errno == EINTR)
                continue;
            perror("poll");
            return -1;
        }
        if (!ready)
            break;
        ssize_t n = recv(fd, buf, sizeof(buf), 0);
        if (n < 0) {
            if (errno == EINTR)
                continue;
            perror("recv");
            return -1;
        }
        int64_t now = now_us();
        if (now >= deadline)
            break;
        if (!start) {
            start = now;
            deadline = start + (p->timed ? STREAM_US + TAIL_US : TRANSFER_US);
        }
        if (n != p->size) {
            s->bad++;
            continue;
        }
        uint32_t seq;
        memcpy(&seq, buf, sizeof(seq));
        seq = ntohl(seq);
        packet(expected, p->size, seq, 17);
        if (seq >= p->count || memcmp(buf, expected, p->size)) {
            s->bad++;
        } else if (seen[seq]) {
            s->dup++;
        } else {
            seen[seq] = 1;
            s->rx++;
            if (p->timed && now - start >= STREAM_US)
                s->late++;
            /* Only the last new ID can start the tail, never an extra packet. */
            if (!p->timed && s->rx == p->count)
                deadline = now + TAIL_US;
        }
    }
    return start != 0;
}

static int send_packets(int fd, const struct profile *p, struct stats *s)
{
    unsigned char buf[STREAM_SIZE];
    int64_t start = now_us();
    for (unsigned seq = 0; seq < p->count; seq++) {
        packet(buf, p->size, seq, 73);
        int64_t due = start + (int64_t)seq * p->interval_us;
        int64_t wait = due - now_us();
        if (wait > 0) {
            struct timespec delay = {.tv_nsec = wait * 1000};
            while (nanosleep(&delay, &delay) < 0) {
                if (errno != EINTR) {
                    perror("nanosleep");
                    return -1;
                }
            }
        }
        if (p->timed && now_us() >= start + STREAM_US)
            break;
        if (send(fd, buf, p->size, 0) != p->size) {
            perror("send");
            return -1;
        }
        s->tx++;
    }
    return 0;
}

static int report(const struct profile *p, const struct stats *s)
{
    unsigned missing = p->count - s->rx;
    int ok = s->tx == p->count && !s->dup && !s->bad;
    printf("BOARD rx=%u tx=%u missing=%u dup=%u bad=%u profile=%s size=%u",
           s->rx, s->tx, missing, s->dup, s->bad, p->name, p->size);
    if (p->timed) {
        unsigned bits = (s->rx - s->late) * p->size * 8;
        printf(" seconds=%d late=%u rx_mbps=%.6f loss_pct=%.6f",
               STREAM_SECONDS, s->late, (double)bits / STREAM_US,
               100.0 * missing / p->count);
        ok = ok && bits >= 49 * STREAM_US && missing * 100 <= p->count;
    } else {
        ok = ok && !missing;
    }
    putchar('\n');
    return ok ? 0 : 1;
}

int main(int argc, char **argv)
{
    struct sockaddr_in local = {.sin_family = AF_INET, .sin_port = htons(46379)};
    struct sockaddr_in peer = {.sin_family = AF_INET, .sin_port = htons(46378)};
    const struct profile *p = NULL;
    for (size_t i = 0; i < sizeof(profiles) / sizeof(profiles[0]); i++) {
        if (!strcmp(argc == 4 ? argv[3] : "standard", profiles[i].name))
            p = &profiles[i];
    }
    if ((argc != 3 && argc != 4) || !p ||
        inet_pton(AF_INET, argv[1], &local.sin_addr) != 1 ||
        inet_pton(AF_INET, argv[2], &peer.sin_addr) != 1) {
        fprintf(stderr, "usage: udp-r4 BOARD_IP PC_IP [standard|small|throughput]\n");
        return 2;
    }

    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0 || bind(fd, (void *)&local, sizeof(local)) < 0 ||
        connect(fd, (void *)&peer, sizeof(peer)) < 0) {
        perror("UDP socket setup");
        return 2;
    }
    puts("R4_UDP_READY");
    fflush(stdout);
    struct stats s = {0};
    int result = receive_packets(fd, p, &s);
    if (result > 0)
        result = send_packets(fd, p, &s);
    close(fd);
    int status = report(p, &s);
    return result < 0 ? 2 : status;
}
