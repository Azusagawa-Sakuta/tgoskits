// Issue #48. Same MPP external-buffer and memcpy paths on both kernels.
#include "heap.h"
#include <algorithm>
#include <array>
#include <dirent.h>
#include <rk_mpi.h>
#include <sched.h>

namespace {
constexpr size_t width = 1920, height = 1080, bytes = width * height * 3 / 2, count = 48;
constexpr int rounds = 5, sessions = 3;

struct Layout {
    size_t pitch, rows;
    void validate(size_t size) const {
        check(pitch >= width && rows >= height && rows <= size / pitch
              && height / 2 <= size / pitch - rows, "short NV12 buffer");
    }
    void copy(Byte *out, const Byte *src) const {
        for (size_t y = 0; y < height; ++y)
            std::memcpy(out + width * y, src + pitch * y, width);
        for (size_t y = 0; y < height / 2; ++y)
            std::memcpy(out + width * (height + y), src + pitch * (rows + y), width);
    }
};

int cpu() {
    int n = sched_getcpu();
    check(n >= 0, "cannot query CPU");
    return n;
}

void affinity(const std::string &core) {
    if (core == "default") return;
    check(core == "0" || core == "4", "expected core 0, 4 or default");
    int n = core[0] - '0';
    cpu_set_t mask;
    CPU_ZERO(&mask);
    CPU_SET(n, &mask);
    check(!sched_setaffinity(0, sizeof(mask), &mask), "sched_setaffinity");
    CPU_ZERO(&mask);
    check(!sched_getaffinity(0, sizeof(mask), &mask) && CPU_COUNT(&mask) == 1
          && CPU_ISSET(n, &mask) && cpu() == n, "affinity mismatch");
}

// Independent of decoder/MPP. Match the observed strides and byte count.
// Alternate the order, checking both results against the same tight picture.
void micro(FILE *log, bool cached, Layout layout, const Byte *picture) {
    size_t size = layout.pitch * (layout.rows + height / 2);
    std::vector<Byte> ram(size, 0xa5), out(bytes);
    for (size_t i = 0; i < height * 3 / 2; ++i) {
        size_t row = i < height ? i : i - height + layout.rows;
        std::memcpy(ram.data() + row * layout.pitch, picture + i * width, width);
    }
    Fd heap, buf;
    heap.open_heap(cached);
    buf.allocate(heap.fd, size);
    auto *dma = static_cast<Byte *>(mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_SHARED, buf.fd, 0));
    check(dma != MAP_FAILED, "micro mmap");
    sync_cpu(buf.fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_WRITE);
    std::memcpy(dma, ram.data(), size);
    sync_cpu(buf.fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_WRITE);
    for (int i = 0; i < 12; ++i) {
        Ns times[2]{}, begin = 0, end = 0;
        int first = cpu();
        for (int j = 0; j < 2; ++j) {
            int d = (i + j) % 2;
            std::fill(out.begin(), out.end(), 0);
            Ns t0 = now();
            if (d) sync_cpu(buf.fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ);
            Ns t1 = now();
            layout.copy(out.data(), d ? dma : ram.data());
            Ns t2 = now();
            if (d) {
                sync_cpu(buf.fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ);
                end = now() - t2;
                begin = t1 - t0;
            }
            times[d] = t2 - t1;
            check(!std::memcmp(out.data(), picture, bytes), "micro pixel mismatch");
        }
        std::fprintf(log, "micro %d %d %d %lld %lld %lld %lld\n",
                     i, first, cpu(), times[0], times[1], begin, end);
    }
    check(!munmap(dma, size), "micro munmap");
}

struct Record {
    int first, last;
    Layout layout;
    Ns submit, wait, inspect, begin, rows, end, release;
};

class Decoder {
    MppCtx ctx = nullptr;
    MppApi *api = nullptr;
    MppFrame frame = nullptr;
    MppBufferGroup group = nullptr;
    std::array<Fd, 20> buffers;
    const bool cached;

    void receive() {
        check(api->decode_get_frame(ctx, &frame) == MPP_OK && frame, "MPP receive failed");
    }

    void configure(size_t size) {
        check(!group && size >= bytes && size <= 32 * 1024 * 1024, "unexpected info change");
        // No CACHABLE flag: MPP 9b56348 skips its implicit read sync on
        // EXT_DMA. We issue and check both ioctls ourselves on each frame.
        check(mpp_buffer_group_get_external(&group, MPP_BUFFER_TYPE_EXT_DMA) == MPP_OK,
              "MPP external buffer group");
        Fd heap;
        heap.open_heap(cached);
        for (size_t i = 0; i < buffers.size(); ++i) {
            buffers[i].allocate(heap.fd, size);
            MppBufferInfo info{};
            info.type = MPP_BUFFER_TYPE_EXT_DMA;
            info.size = size;
            info.fd = buffers[i].fd;
            info.index = int(i);
            check(mpp_buffer_commit(group, &info) == MPP_OK, "MPP buffer commit");
        }
        check(api->control(ctx, MPP_DEC_SET_EXT_BUF_GROUP, group) == MPP_OK
              && api->control(ctx, MPP_DEC_SET_INFO_CHANGE_READY, nullptr) == MPP_OK,
              "MPP external group setup");
    }

public:
    explicit Decoder(bool cached) : cached(cached) {
        check(mpp_create(&ctx, &api) == MPP_OK, "mpp_create");
        RK_U32 split = 0, immediate = 1;
        RK_S64 timeout = 2000;
        if (api->control(ctx, MPP_DEC_SET_PARSER_SPLIT_MODE, &split) != MPP_OK
            || api->control(ctx, MPP_DEC_SET_IMMEDIATE_OUT, &immediate) != MPP_OK
            || api->control(ctx, MPP_SET_OUTPUT_TIMEOUT, &timeout) != MPP_OK
            || mpp_init(ctx, MPP_CTX_DEC, MPP_VIDEO_CodingAVC) != MPP_OK) {
            mpp_destroy(ctx);
            throw std::runtime_error("MPP H.264 init");
        }
    }

    ~Decoder() {
        if (frame) mpp_frame_deinit(&frame);
        if (ctx) mpp_destroy(ctx);
        if (group) mpp_buffer_group_put(group);
    }

    void finish(FILE *log) {
        // MPP unmaps imported EXT_DMA buffers but the application owns the fds.
        auto status = mpp_destroy(ctx);
        ctx = nullptr;
        check(status == MPP_OK, "MPP destroy");
        const int unused = mpp_buffer_group_unused(group);
        std::fprintf(log, "pool %d %zu\n", unused, buffers.size());
        check(unused == int(buffers.size()), "MPP retained external frames");
        status = mpp_buffer_group_put(group);
        group = nullptr;
        check(status == MPP_OK, "MPP group release");
        for (auto &buf : buffers) buf.release();
    }

    Record decode(Byte *src, size_t length, size_t pts, Byte *out) {
        int first = cpu();
        Ns t0 = now();
        MppPacket packet = nullptr;
        check(mpp_packet_init(&packet, src, length) == MPP_OK, "MPP packet init");
        mpp_packet_set_pts(packet, pts);
        auto status = api->decode_put_packet(ctx, packet);
        mpp_packet_deinit(&packet);
        check(status == MPP_OK, "MPP rejected packet");
        Ns t1 = now();
        receive();
        if (mpp_frame_get_info_change(frame)) {
            size_t size = mpp_frame_get_buf_size(frame);
            mpp_frame_deinit(&frame);
            configure(size);
            receive();
        }
        Ns t2 = now();
        check(!mpp_frame_get_info_change(frame) && !mpp_frame_get_errinfo(frame)
              && !mpp_frame_get_discard(frame) && mpp_frame_get_pts(frame) == RK_S64(pts)
              && mpp_frame_get_width(frame) == width && mpp_frame_get_height(frame) == height
              && mpp_frame_get_fmt(frame) == MPP_FMT_YUV420SP
              && !mpp_frame_get_offset_x(frame) && !mpp_frame_get_offset_y(frame),
              "invalid MPP frame, layout or timestamp");
        Layout layout{mpp_frame_get_hor_stride(frame), mpp_frame_get_ver_stride(frame)};
        MppBuffer buffer = mpp_frame_get_buffer(frame);
        check(group && buffer, "missing external frame");
        layout.validate(mpp_buffer_get_size(buffer));
        int fd = mpp_buffer_get_fd(buffer);
        check(fd >= 0 && std::any_of(buffers.begin(), buffers.end(),
                                    [fd](const Fd &f) { return f.fd == fd; }),
              "MPP did not return a selected heap buffer");
        auto *pixels = static_cast<const Byte *>(mpp_buffer_get_ptr(buffer));
        check(pixels && pixels != MAP_FAILED, "MPP buffer mmap");
        Ns t3 = now();
        sync_cpu(fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ);
        Ns t4 = now();
        layout.copy(out, pixels);
        Ns t5 = now();
        sync_cpu(fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ);
        Ns t6 = now();
        check(mpp_frame_deinit(&frame) == MPP_OK, "MPP frame release");
        Ns t7 = now();
        return {first, cpu(), layout, t1-t0, t2-t1, t3-t2, t4-t3, t5-t4, t6-t5, t7-t6};
    }
};

struct Input {
    std::vector<Byte> stream, reference;
    std::vector<size_t> offsets;

    explicit Input(const std::string &kind) : reference(bytes * count) {
        check(kind == "ip" || kind == "idr", "unknown clip");
        std::string base = "1080-" + kind;
        std::ifstream clip(base + ".h264", std::ios::binary), ref(base + ".nv12", std::ios::binary);
        check(clip && ref, "input missing");
        stream.assign(std::istreambuf_iterator<char>(clip), {});
        const Byte aud[] = {0, 0, 0, 1, 9};
        for (size_t i = 0; i + sizeof(aud) <= stream.size(); ++i)
            if (!std::memcmp(stream.data() + i, aud, sizeof(aud))) offsets.push_back(i);
        check(offsets.size() == count && offsets.front() == 0, "expected 48 access units");
        offsets.push_back(stream.size());
        ref.read(reinterpret_cast<char *>(reference.data()), reference.size());
        check(ref && ref.peek() == EOF, "invalid reference size");
    }
};

int descriptors() {
    DIR *dir = opendir("/proc/self/fd");
    check(dir, "cannot open /proc/self/fd");
    int n = 0;
    while (auto *entry = readdir(dir))
        if (entry->d_name[0] != '.') ++n;
    closedir(dir);
    return n;
}

Counters health(FILE *log, const char *phase, int session) {
    auto c = snapshot(true);  // Reject missing health fields as well as unhealthy values.
    std::fprintf(log, "%s %d %lld %lld %lld %lld %lld true false 0 %d\n",
                 phase, session, c.submitted, c.completed, c.irq, c.errors, c.timeouts, descriptors());
    std::fflush(log);
    return c;
}

void run(FILE *log, bool cached, Input &input) {
    std::vector<Byte> out(bytes * count);
    Layout layout{};
    for (int session = 0; session < sessions; ++session) {
        auto before = health(log, "before", session);
        Decoder decoder(cached);
        for (int r = 0; r < rounds; ++r) {
            std::array<Record, count> records;
            Ns start = now(CLOCK_PROCESS_CPUTIME_ID);
            for (size_t i = 0; i < count; ++i) {
                size_t at = input.offsets[i];
                records[i] = decoder.decode(input.stream.data() + at, input.offsets[i + 1] - at,
                                            count * r + i, out.data() + i * bytes);
            }
            Ns used = now(CLOCK_PROCESS_CPUTIME_ID) - start;
            std::fprintf(log, "round %d %d %lld\n", session, r, used);
            for (size_t i = 0; i < count; ++i) {
                const auto &a = records[i];
                layout = a.layout;
                const Byte *actual = out.data() + bytes * i;
                const Byte *expected = input.reference.data() + bytes * i;
                bool ok = !std::memcmp(actual, expected, bytes);
                std::fprintf(log, "frame %zu %d %d %zu %zu %lld %lld %lld %lld %lld %lld %lld %d\n",
                             count * r + i, a.first, a.last, layout.pitch, layout.rows, a.submit,
                             a.wait, a.inspect, a.begin, a.rows, a.end, a.release, int(ok));
                if (!ok) {
                    auto mismatch = std::mismatch(actual, actual + bytes, expected);
                    std::fprintf(log, "mismatch %zu %td %u %u\n", i, mismatch.first - actual,
                                 unsigned(*mismatch.first), unsigned(*mismatch.second));
                    throw std::runtime_error("FFmpeg pixel mismatch");
                }
            }
            std::fflush(log);
        }
        decoder.finish(log);
        auto after = health(log, "after", session);
        check(after.submitted - before.submitted == Ns(rounds * count)
              && after.completed - before.completed == Ns(rounds * count)
              && after.errors == before.errors && after.timeouts == before.timeouts,
              "VDPU383 counters disagree");
    }
    micro(log, cached, layout, input.reference.data());
}

// Test MPP's fd import and mmap on virt too, independent of the decoder.
void probe_group(bool cached) {
    Fd heap, buf;
    heap.open_heap(cached);
    buf.allocate(heap.fd, bytes);
    MppBufferGroup group = nullptr;
    MppBufferInfo info{};
    info.type = MPP_BUFFER_TYPE_EXT_DMA;
    info.size = bytes;
    info.fd = buf.fd;
    MppBuffer buffer = nullptr;
    check(mpp_buffer_group_get_external(&group, info.type) == MPP_OK
          && mpp_buffer_commit(group, &info) == MPP_OK
          && mpp_buffer_get(group, &buffer, bytes) == MPP_OK
          && mpp_buffer_get_fd(buffer) == buf.fd, "MPP external import");
    auto *ptr = static_cast<Byte *>(mpp_buffer_get_ptr(buffer));
    check(ptr && ptr != MAP_FAILED, "MPP external mmap");
    sync_cpu(buf.fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_WRITE);
    std::memset(ptr, 0x42, bytes);
    sync_cpu(buf.fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_WRITE);
    sync_cpu(buf.fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ);
    const bool ok = std::all_of(ptr, ptr + bytes, [](Byte x) { return x == 0x42; });
    sync_cpu(buf.fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ);
    check(ok && mpp_buffer_put(buffer) == MPP_OK && mpp_buffer_group_unused(group) == 1
          && mpp_buffer_group_put(group) == MPP_OK, "MPP external release");
    buf.release();
    std::puts("EXTERNAL_GROUP_OK");
}

void selftest(const std::string &kind) {
    Input input(kind);
    Layout layout{2048, 1088};
    std::vector<Byte> padded(layout.pitch * (layout.rows + height / 2), 0xff), out(bytes);
    layout.validate(padded.size());
    bool rejected = false;
    try { layout.validate(padded.size() - 1); }
    catch (const std::runtime_error &) { rejected = true; }
    check(rejected, "truncated UV plane accepted");
    for (size_t i = 0; i < count; ++i) {
        const Byte *src = input.reference.data() + i * bytes;
        for (size_t y = 0; y < height; ++y)
            std::memcpy(padded.data() + y * 2048, src + y * width, width);
        for (size_t y = 0; y < height / 2; ++y)
            std::memcpy(padded.data() + (1088 + y) * 2048, src + (height + y) * width, width);
        layout.copy(out.data(), padded.data());
        check(!std::memcmp(out.data(), src, bytes), "padded copy mismatch");
    }
    std::printf("LAYOUT_OK %s %zu frames\n", kind.c_str(), count);
}
} // namespace

int main(int argc, char **argv) {
    try {
        if (argc == 3 && std::string(argv[1]) == "--selftest") {
            selftest(argv[2]);
            return 0;
        }
        check(argc == 3 || argc == 5, "usage: output baseline|cached --probe | KIND CORE LOG");
        bool cached = std::string(argv[1]) == "cached";
        check(cached || std::string(argv[1]) == "baseline", "unknown mode");
        if (argc == 3) {
            check(std::string(argv[2]) == "--probe", "expected --probe");
            probe(cached);
            affinity("0");
            probe_group(cached);
            std::printf("CPU_PROBE_OK cpu=%d fds=%d ns=%lld\n", cpu(), descriptors(),
                        now(CLOCK_PROCESS_CPUTIME_ID));
            return 0;
        }
        affinity(argv[3]);
        Input input(argv[2]);
        FILE *log = std::fopen(argv[4], "wx");
        check(log, "cannot create fresh log");
        std::fprintf(log, "run %s %s %s 1920 1080 3110400\n", argv[1], argv[2], argv[3]);
        run(log, cached, input);
        std::fprintf(log, "done\n");
        check(!std::fclose(log), "cannot flush log");
        return 0;
    } catch (const std::exception &error) {
        std::fprintf(stderr, "output: %s (errno=%d)\n", error.what(), errno);
        return 1;
    }
}
