// SPDX-License-Identifier: GPL-3.0-or-later
// Native side of the Rust automation differential test. Input positions
// are exact audio-domain superclock ticks. Stdout carries only float bits.
#include "evoral/ControlList.h"
#include "evoral/Curve.h"
#include "temporal/superclock.h"
#include <cstdint>
#include <cstring>
#include <iostream>
#include <map>
#include <string>
#include <vector>

int main () {
    using namespace Evoral;
    using namespace Temporal;
    std::ios::sync_with_stdio (false);
    set_superclock_ticks_per_second (508032000);
    const std::map<std::string, ControlList::InterpolationStyle> laws{
        {"linear", ControlList::Linear},
        {"spline", ControlList::Curved},
        {"gain", ControlList::Exponential},
        {"log", ControlList::Logarithmic},
        {"step", ControlList::Discrete}};
    Parameter param (0);
    ParameterDescriptor desc;
    desc.normal = 1;
    desc.lower = 0;
    desc.upper = 2;
    std::string mode;
    size_t count, blocks;
    while (std::cin >> mode >> count >> blocks) {
        if (count > 65536 || blocks > 65536 || !laws.count (mode))
            return 2;
        desc.lower = mode == "log" ? 0.0001f : 0.f;
        ControlList list (param, desc, TimeDomainProvider (AudioTime));
        list.create_curve ();
        list.set_interpolation (laws.at (mode));
        if (list.interpolation () != laws.at (mode))
            return 3;
        for (size_t i = 0; i < count; ++i) {
            int64_t at;
            double value;
            if (!(std::cin >> at >> value) || at < 0)
                return 4;
            list.fast_simple_add (timepos_t::from_superclock (at), value);
        }
        for (size_t k = 0; k < blocks; ++k) {
            int64_t start, end;
            size_t n;
            if (!(std::cin >> start >> end >> n) || start < 0 || end <= start || n == 0 ||
                n > 1048576)
                return 5;
            // Read once with the position left by the preceding block and
            // once after a seek. Both must produce identical float bits.
            auto read = [&] (std::vector<float> &v) {
                v.back () = -987.f;
                list.curve ().get_vector (timepos_t::from_superclock (start),
                                          timepos_t::from_superclock (end), v.data (), n);
                return v.back () == -987.f;
            };
            std::vector<float> output (n + 1, -999.f), seek (n + 1, -333.f);
            if (!read (output))
                return 7;
            list.lookup_cache ().left = timepos_t::max (AudioTime);
            if (!read (seek))
                return 7;
            if (std::memcmp (seek.data (), output.data (), n * sizeof (float))) {
                std::cerr << "seek differs " << mode << " " << count << " " << start << " " << end
                          << " " << n << std::endl;
                return 8;
            }
            std::cout.write (reinterpret_cast<char const *> (output.data ()), n * sizeof (float));
        }
    }
    return std::cin.eof () && std::cout.good () ? 0 : 6;
}
