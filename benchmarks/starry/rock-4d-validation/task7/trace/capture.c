/* Companion for the optional ab7240a71 test-image patch. */
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

typedef unsigned long long Row[6];
#define TRACE _IOWR('N', 0x72, Row)
_Static_assert(TRACE == 0xc0304e72, "unexpected trace ABI");

int main(int argc, char **argv)
{
    if (argc != 2 || (strcmp(argv[1], "start") && strcmp(argv[1], "dump"))) {
        fprintf(stderr, "usage: capture start|dump\n");
        return 2;
    }
    int fd = open("/dev/dri/card1", O_RDWR);
    if (fd < 0) {
        perror("open card1");
        return 1;
    }
    int dump = !strcmp(argv[1], "dump");
    Row header = {dump, 0};
    if (ioctl(fd, TRACE, header)) {
        perror("trace control");
        return 1;
    }
    if (dump) {
        if (!header[0] || header[0] > header[1] || header[1] != 24576) {
            fprintf(stderr, "empty, incompatible or overflowing capture (%llu/%llu)\n",
                    header[0], header[1]);
            return 1;
        }
        printf("T07 1 %llu\n", header[0]);
        for (unsigned long long i = 0; i < header[0]; ++i) {
            Row row = {2, i};
            if (ioctl(fd, TRACE, row)) {
                perror("trace read");
                return 1;
            }
            printf("%llu %llu %llu %llu %llu %llu %llu\n", i, row[0], row[1], row[2],
                   row[3], row[4], row[5]);
        }
    }
    return close(fd) || fflush(stdout) || ferror(stdout);
}
