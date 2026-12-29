// Exercise the same reader used before and after each timed decode phase.
#include "bench.h"
#include <sstream>

static Counters read_status(const std::string &text) {
    std::istringstream input(text);
    return parse_snapshot(input);
}

int main() {
    const std::string counters = "submitted: 28\ncompleted: 27\nirq_handled: 26\n"
                                 "hw_errors: 2\ntimeouts: 1\n";
    const std::string legacy = "available: true\n" + counters;
    const std::string current = "available: true\nfaulted: false\n" + counters + "retained_dma: 0\n";
    const std::string health = "faulted: false\nretained_dma: 0\n";
    std::istringstream strict_legacy(legacy), strict_current(current);
    if (parse_snapshot(strict_current, true).submitted != 28) return 1;
    try {
        parse_snapshot(strict_legacy, true);
        return 1;
    } catch (const std::runtime_error &) {}
    for (const auto &text : {legacy, current, health + legacy}) {
        const auto c = read_status(text);
        if (c.submitted != 28 || c.completed != 27 || c.irq != 26 ||
            c.errors != 2 || c.timeouts != 1) return 1;
    }
    const std::string partial = legacy.substr(0, legacy.find("timeouts:"));
    for (const auto &bad : {"available: false\n" + counters,
                            legacy + "faulted: true\nretained_dma: 0\n",
                            legacy + "faulted: false\nretained_dma: 1\n",
                            legacy + "faulted: false\n", legacy + "retained_dma: 0\n",
                            legacy + "completed: 27\nsubmitted: 28\n",
                            legacy + "faulted: false\nretained_dma: 0x\n",
                            partial, partial + "timeouts: -1\n", partial + "timeouts: -0\n",
                            partial + "timeouts: 9223372036854775808\n",
                            partial + "timeouts: \n", partial + "extra: 0\n"}) {
        try {
            read_status(bad);
            return 1;
        } catch (const std::runtime_error &) {}
    }
    return 0;
}
