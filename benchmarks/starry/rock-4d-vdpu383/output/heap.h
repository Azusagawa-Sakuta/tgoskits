// Linux UAPI only. Keep explicit CPU sync outside MPP for separate timing.
#pragma once
#include "../bench.h"
#include <cerrno>
#include <fcntl.h>
#include <linux/dma-buf.h>
#include <linux/dma-heap.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>

struct Fd {
    int fd = -1;
    Fd() = default;
    Fd(const Fd &) = delete;
    Fd &operator=(const Fd &) = delete;
    ~Fd() { if (fd >= 0) close(fd); }

    void open_heap(bool cached) {
        fd = open(cached ? "/dev/dma_heap/vdpu383-frame" : "/dev/dma_heap/system", O_RDWR | O_CLOEXEC);
        check(fd >= 0, "cannot open selected output heap");
    }

    void allocate(int heap, size_t size) {
        dma_heap_allocation_data req{};
        req.len = size;
        req.fd_flags = O_RDWR | O_CLOEXEC;
        check(ioctl(heap, DMA_HEAP_IOCTL_ALLOC, &req) == 0, "DMA_HEAP_IOCTL_ALLOC failed");
        fd = int(req.fd);
    }

    void release() {
        int n = fd;
        fd = -1;
        check(close(n) == 0, "dma-buf close failed");
    }
};

inline void sync_cpu(int fd, uint64_t flags) {
    dma_buf_sync req{flags};
    while (ioctl(fd, DMA_BUF_IOCTL_SYNC, &req) < 0) {
        check(errno == EINTR || errno == EAGAIN, "DMA_BUF_IOCTL_SYNC failed");
    }
}

// This probe also runs on QEMU virt with the kernel vdpu383 feature enabled.
// It exercises real file operations without submitting a decode request.
inline void probe(bool cached) {
    Fd heap, buf;
    heap.open_heap(cached);
    dma_heap_allocation_data bad{};
    bad.fd_flags = O_RDWR;
    check(ioctl(heap.fd, DMA_HEAP_IOCTL_ALLOC, &bad) < 0 && errno == EINVAL, "zero allocation");
    if (cached) {
        bad.len = 4096;
        bad.heap_flags = 1;
        check(ioctl(heap.fd, DMA_HEAP_IOCTL_ALLOC, &bad) < 0 && errno == EINVAL, "heap_flags");
    }
    buf.allocate(heap.fd, 4097);
    check(lseek(buf.fd, 0, SEEK_END) == 8192 && lseek(buf.fd, 0, SEEK_SET) == 0, "dma-buf size");
    check(fcntl(buf.fd, F_GETFD) == FD_CLOEXEC, "missing close-on-exec");
    if (cached) {
        for (uint64_t flags : {0, 4, 8, 9}) {
            dma_buf_sync req{flags};
            check(ioctl(buf.fd, DMA_BUF_IOCTL_SYNC, &req) < 0 && errno == EINVAL, "bad sync flags");
        }
        check(ioctl(buf.fd, DMA_BUF_IOCTL_SYNC, nullptr) < 0 && errno == EFAULT, "bad sync pointer");
    }
    auto *all = static_cast<Byte *>(mmap(nullptr, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, buf.fd, 0));
    auto *tail = static_cast<Byte *>(mmap(nullptr, 4096, PROT_READ, MAP_SHARED, buf.fd, 4096));
    check(all != MAP_FAILED && tail != MAP_FAILED, "dma-buf mmap");
    sync_cpu(buf.fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_RW);
    check(all[0] == 0 && tail[4095] == 0, "uninitialized dma-buf");
    all[8191] = 0x5a;
    sync_cpu(buf.fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_RW);
    sync_cpu(buf.fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ);
    check(tail[4095] == 0x5a, "incoherent dma-buf aliases");
    sync_cpu(buf.fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ);
    buf.release();
    check(munmap(all, 8192) == 0, "full unmap");
    Fd next;
    next.allocate(heap.fd, 8192);
    // No device can write this buffer. The last mapping must still pin it.
    check(tail[4095] == 0x5a && munmap(tail, 4096) == 0, "mapping outlived allocation");
    std::puts("HEAP_PROBE_OK");
}
