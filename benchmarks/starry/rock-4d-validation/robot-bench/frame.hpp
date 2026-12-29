#pragma once

#include <algorithm>
#include <array>
#include <cstdint>
#include <cstring>
#include <ostream>
#include <stdexcept>
#include <string>
#include <vector>

namespace bench {
// Local, native-endian traffic. The header is included in the requested byte count.
struct Header {
    uint64_t stream, generation, seq, sent_ns, input;
};
static_assert(sizeof(Header) == 40);

inline uint64_t stream_id(const std::string &topic) {
    uint64_t id = 14695981039346656037ULL;
    for (unsigned char c : topic) id = (id ^ c) * 1099511628211ULL;
    return id;
}

inline uint64_t pattern(const Header &h) {
    uint64_t x = h.stream ^ h.sent_ns ^ (h.seq * 0x9e3779b97f4a7c15ULL);
    x = (x ^ (x >> 30) ^ h.input) * 0xbf58476d1ce4e5b9ULL;
    x = (x ^ (x >> 27) ^ h.generation) * 0x94d049bb133111ebULL;
    return x ^ (x >> 31);
}

// Different words within every frame so that misplaced fragments are visible.
inline void fill(std::vector<uint8_t> &data, const Header &h) {
    if (data.size() < sizeof(h)) throw std::invalid_argument("short frame");
    std::memcpy(data.data(), &h, sizeof(h));
    const auto key = pattern(h);
    size_t i = sizeof(h);
    for (; i + 8 <= data.size(); i += 8) {
        const uint64_t word = key + i;
        std::memcpy(&data[i], &word, 8);
    }
    if (i < data.size()) {
        const uint64_t word = key + i;
        std::memcpy(&data[i], &word, data.size() - i);
    }
}

inline bool valid(const std::vector<uint8_t> &data, size_t bytes, uint64_t stream,
                  uint64_t now, Header &h) {
    if (data.size() != bytes || bytes < sizeof(h)) return false;
    std::memcpy(&h, data.data(), sizeof(h));
    if (h.stream != stream || !h.seq || !h.sent_ns || h.sent_ns > now) return false;
    const auto key = pattern(h);
    uint64_t diff = 0;
    size_t i = sizeof(h);
    for (; i + 8 <= bytes; i += 8) {
        uint64_t word;
        std::memcpy(&word, &data[i], 8);
        diff |= word ^ (key + i);
    }
    const uint64_t tail = key + i;
    return !diff && (i == bytes || std::memcmp(&data[i], &tail, bytes - i) == 0);
}

struct Stats {
    uint64_t generation = 0, last = 0, count = 0, bad = 0, reordered = 0, gaps = 0;
    uint64_t sum_ns = 0, peak_us = 0, first_ns = 0, last_ns = 0;
    // 1 us bins through 1024 us, then 512 bins per octave. No per-frame growth.
    std::array<uint32_t, 1024 + 24 * 512> bins{};

    bool accept(const Header &h, uint64_t now) {
        if (h.generation < generation || (h.generation == generation && h.seq <= last)) {
            ++reordered;
            return false;
        }
        if (generation != h.generation) {
            generation = h.generation;
            last = 0;
        }
        if (last) gaps += h.seq - last - 1;
        last = h.seq;
        if (!count++) first_ns = now;
        last_ns = now;
        const auto delay = now - h.sent_ns;
        sum_ns += delay;
        uint64_t us = (delay + 999) / 1000;
        peak_us = std::max(peak_us, us);
        size_t base = 0;
        while (us >= 1024 && base < bins.size() - 1024) {
            us >>= 1;
            base += 512;
        }
        ++bins[base + std::min<uint64_t>(us, 1023)];
        return true;
    }

    uint64_t percentile(unsigned p) const {
        if (!count) return 0;
        uint64_t cumulative = 0;
        for (size_t i = 0; i < bins.size(); ++i) {
            cumulative += bins[i];
            if (cumulative * 100 >= count * p) {
                const size_t shift = i < 1024 ? 0 : i / 512 - 1;
                return std::min<uint64_t>(peak_us, ((i - shift * 512 + 1) << shift) - 1);
            }
        }
        return peak_us;
    }

    void report(std::ostream &out) const {
        out << "{\"received\":" << count << ",\"bad\":" << bad
            << ",\"reordered\":" << reordered << ",\"gaps\":" << gaps
            << ",\"sum_ns\":" << sum_ns << ",\"p95_us\":" << percentile(95)
            << ",\"p99_us\":" << percentile(99) << ",\"max_us\":" << peak_us
            << ",\"first_ns\":" << first_ns << ",\"last_ns\":" << last_ns << '}';
    }
};
} // namespace bench
