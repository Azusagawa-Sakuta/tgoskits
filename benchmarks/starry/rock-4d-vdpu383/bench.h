// Common timing and output contract for the two single-stream decoders.
#pragma once
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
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

inline Counters snapshot() {
    std::ifstream proc("/proc/vdpu383");
    std::string key, available;
    Counters result{};
    check(proc >> key >> available && key == "available:" && available == "true"
          && proc >> key >> result.submitted && key == "submitted:"
          && proc >> key >> result.completed && key == "completed:"
          && proc >> key >> result.irq && key == "irq_handled:"
          && proc >> key >> result.errors && key == "hw_errors:"
          && proc >> key >> result.timeouts && key == "timeouts:",
          "missing, unavailable or incompatible /proc/vdpu383");
    return result;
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
