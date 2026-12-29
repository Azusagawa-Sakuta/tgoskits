#include "frame.hpp"
#include <stdexcept>

static void check(bool ok) {
    if (!ok) throw std::runtime_error("frame test failed");
}

int main() {
    using namespace bench;
    const Header h{stream_id("/test/lidar"), 1, 3, 50000, 718};
    for (size_t n : {64, 65, 127, 512, 1024, 65536, 262144, 921600, 1048576, 2764800, 4194304}) {
        std::vector<uint8_t> data(n);
        Header got{};
        fill(data, h);
        check(valid(data, n, h.stream, h.sent_ns, got));
        check(got.seq == h.seq && got.input == h.input);
        check(!valid(data, n - 1, h.stream, h.sent_ns, got));
        check(!valid(data, n, h.stream + 1, h.sent_ns, got));
        check(!valid(data, n, h.stream, h.sent_ns - 1, got));
        for (size_t i : {size_t{0}, size_t{16}, sizeof(Header), n / 2, n - 1}) {
            data[i] ^= 1;
            check(!valid(data, n, h.stream, h.sent_ns, got));
            data[i] ^= 1;
        }
    }
    std::vector<uint8_t> empty;
    try {
        fill(empty, h);
        check(false);
    } catch (const std::invalid_argument &) {}
    Stats stats;
    auto frame = h;
    for (size_t i = 1; i <= 100; ++i) {
        frame.seq = i;
        check(stats.accept(frame, frame.sent_ns + i * 1000));
    }
    check(stats.percentile(95) == 95 && stats.percentile(99) == 99);
    check(!stats.accept(frame, frame.sent_ns));
    frame.seq += 3;
    check(stats.accept(frame, frame.sent_ns + 5000000));
    check(stats.gaps == 2 && stats.reordered == 1 && stats.percentile(100) == 5000);
    ++frame.generation;
    frame.seq = 1;
    check(stats.accept(frame, frame.sent_ns + 12000000));
    check(!stats.accept(h, frame.sent_ns + 12000000));
}
