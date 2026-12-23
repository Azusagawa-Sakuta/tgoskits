#ifndef TASK7_GEM_H
#define TASK7_GEM_H

#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>
#include <unistd.h>

/* Starry card1 ABI from RknpuMemCreate in rockchip-npu/src/ioctrl.rs. */
struct gem_create {
    uint32_t handle, flags;
    uint64_t size, object, dma, sram;
    int32_t domain;
    uint32_t mask;
};

#define CREATE _IOWR('d', 0x42, struct gem_create)

static void die(const char *what)
{
    perror(what);
    exit(1);
}

static int card(void)
{
    int fd = open("/dev/dri/card1", O_RDWR | O_CLOEXEC);
    if (fd < 0)
        die("card1");
    return fd;
}

static void allocate(int fd, size_t bytes)
{
    struct gem_create gem = {.size = bytes};
    if (ioctl(fd, CREATE, &gem))
        die("GEM create");
}

static void checked_close(int fd)
{
    if (close(fd))
        die("close");
}
#endif
