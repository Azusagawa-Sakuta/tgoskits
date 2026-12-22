// Common timing and output contract for the two single-stream decoders.
#pragma once
#include <charconv>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
#include <map>
#include <stdexcept>
#include <string>
#include <time.h>
#include <vector>

using Byte = unsigned char;
using Ns = long long;

inline void check(bool ok, const char *message) {
    if (!ok) throw std::runtime_error(message);
}

inline Ns now(clockid_t id = CLOCK_MONOTONIC) {
    timespec t{};
    check(clock_gettime(id, &t) == 0, "clock_gettime failed");
    return t.tv_sec * 1000000000LL + t.tv_nsec;
}

struct Sample {
    Ns decode, copy;
};

struct Counters {
    long long submitted, completed, irq, errors, timeouts;
};

// Older kernels report six fields. The new ABI adds both health indicators.
// Snapshot parsing and health checks stay outside the timed decode loop.
inline Counters parse_snapshot(std::istream &input, bool require_health = false) {
    std::map<std::string, std::string> fields;
    for (std::string line; std::getline(input, line);) {
        const auto separator = line.find(": ");
        check(separator != std::string::npos && separator != 0, "malformed VDPU383 field");
        check(fields.emplace(line.substr(0, separator), line.substr(separator + 2)).second,
              "duplicate VDPU383 field");
    }
    check(input.eof() && !input.bad(), "cannot read /proc/vdpu383");
    auto field = [&](const char *key) -> const std::string & {
        auto it = fields.find(key);
        check(it != fields.end(), "missing VDPU383 field");
        return it->second;
    };
    auto counter = [&](const char *key) {
        const auto &s = field(key);
        long long value = 0;
        const auto end = s.data() + s.size();
        const auto parsed = std::from_chars(s.data(), end, value);
        check(parsed.ec == std::errc{} && parsed.ptr == end && s.front() != '-',
              "invalid VDPU383 counter");
        return value;
    };
    check(field("available") == "true", "VDPU383 unavailable");
    check((!require_health && fields.size() == 6) || fields.size() == 8, "incompatible /proc/vdpu383");
    if (fields.size() == 8) {
        check(field("faulted") == "false", "VDPU383 faulted");
        check(counter("retained_dma") == 0, "VDPU383 retained DMA buffers");
    }
    return {counter("submitted"), counter("completed"), counter("irq_handled"),
            counter("hw_errors"), counter("timeouts")};
}

inline Counters snapshot(bool require_health = false) {
    std::ifstream proc("/proc/vdpu383");
    return parse_snapshot(proc, require_health);
}

template<class Decoder>
int benchmark(int argc, char **argv, const char *backend, bool hardware) {
    try {
        check(argc == 7, "usage: decoder clip.h264 output.nv12 width height warmup measured");
        const int w = std::stoi(argv[3]), h = std::stoi(argv[4]);
        const int warmup = std::stoi(argv[5]), measured = std::stoi(argv[6]);
        check(w > 0 && w <= 1920 && !(w % 2) && h > 0 && h <= 1080 && !(h % 2)
              && warmup >= 2 && measured >= 2, "invalid benchmark parameters");
        const size_t bytes = w * h * 3 / 2;
        std::ifstream input(argv[1], std::ios::binary);
        check(input.good(), "cannot open clip");
        std::vector<Byte> stream((std::istreambuf_iterator<char>(input)), {});
        // The generator emits one four-byte start code and AUD per picture.
        std::vector<size_t> starts;
        const Byte aud[] = {0, 0, 0, 1, 9};
        for (size_t i = 0; i + sizeof(aud) <= stream.size(); ++i)
            if (!std::memcmp(stream.data() + i, aud, sizeof(aud))) starts.push_back(i);
        check(starts.size() == size_t(warmup) + measured && starts.front() == 0,
              "unexpected access unit count");
        starts.push_back(stream.size());
        Decoder decoder;
        std::ofstream out(argv[2], std::ios::binary);
        check(out.good(), "cannot open NV12 file");

        for (int phase = 0; phase < 2; ++phase) {
            const char *name = phase ? "measured" : "warmup";
            const int count = phase ? measured : warmup;
            const size_t base = phase ? warmup : 0;
            std::vector<Sample> samples(count);
            std::vector<Byte> output(bytes * count);
            const auto before = hardware ? snapshot() : Counters{};
            const Ns cpu_start = now(CLOCK_PROCESS_CPUTIME_ID);
            for (int i = 0; i < count; ++i) {
                const size_t n = base + i;
                auto length = starts[n + 1] - starts[n];
                check(length <= INT32_MAX, "access unit too large");
                const Ns start = now();
                decoder.decode(stream.data() + starts[n], int(length), n + 1, w, h);
                const Ns ready = now();
                decoder.copy(output.data() + i * bytes, w, h);
                const Ns end = now();
                samples[i] = {ready - start, end - ready};
            }
            const Ns cpu = now(CLOCK_PROCESS_CPUTIME_ID) - cpu_start;
            const auto after = hardware ? snapshot() : Counters{};
            const Ns start = now();
            out.write(reinterpret_cast<const char *>(output.data()), output.size());
            out.flush();
            const Ns write = now() - start;
            check(out.good(), "NV12 write failed");
            for (int i = 0; i < count; ++i)
                std::printf("FRAME %zu %d %d %lld %lld\n", base + i, w, h,
                            samples[i].decode, samples[i].copy);
            std::printf("PHASE %s %s %d %lld %lld\n", backend, name, count, cpu, write);
            if (hardware)
                std::printf("COUNTERS %s %lld %lld %lld %lld %lld\n", name,
                            after.submitted - before.submitted, after.completed - before.completed,
                            after.irq - before.irq, after.errors - before.errors,
                            after.timeouts - before.timeouts);
        }
        out.close();
        check(out.good(), "NV12 close failed");
        return 0;
    } catch (const std::exception &error) {
        std::fprintf(stderr, "%s: %s\n", backend, error.what());
        return 1;
    }
}
