// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <algorithm>
#include <cstdint>

namespace dawlab {
// A 64/48k block left only 133 us for timeout wakeup, DSP bypass and the
// rest of the JACK graph. A stopped worker consumed the following input
// block in repeated trials. Reserve 600 us at short periods, up to half
// the block. The ordinary deadline is already 90% of a period, capped at
// 50 ms. This never increases it and does not apply during offline export.
constexpr int64_t capture_ns(int64_t ordinary) noexcept {
    const auto period = ordinary * 10 / 9;
    return std::min(ordinary, std::max(period / 2, period - 600000));
}
}
