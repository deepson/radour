// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "../../common/communication/deadline.h"
#include <map>
#include <memory>
#include <mutex>
#include <optional>
#include <string>

namespace dawlab {
// Two clients loaded RTLD_LOCAL can point at the very same Wine PID.
// This is a process-local GCC STB_GNU_UNIQUE object shared by the two
// native libraries. Only the constructor touches the map or uses its mutex.
// Never share an outage across prefixes, engines or different groups.
struct GroupState {
    std::atomic<bool> failed{false};
    std::atomic<int64_t> skip_until{0};
};
struct Groups {
    using Key = std::pair<std::string, std::string>;
    std::mutex mutex;
    std::map<Key, std::weak_ptr<GroupState>> active;
    std::shared_ptr<GroupState> join(const std::string& prefix, const std::string& name) {
        std::lock_guard lock(mutex);
        std::erase_if(active, [](const auto& entry) { return entry.second.expired(); });
        auto& current = active[{prefix, name}];
        if (auto state = current.lock()) return state;
        auto state = std::make_shared<GroupState>();
        current = state;
        return state;
    }
};
__attribute__((visibility("default"))) inline Groups radour_v1_groups;

class ClientHealth : public Health {
    const std::shared_ptr<GroupState> group_;

   public:
    ClientHealth(const std::optional<std::string>& name, const std::string& prefix)
        : group_(name ? radour_v1_groups.join(prefix, *name) : nullptr) {}

    bool lost() noexcept {
        if (failed.load()) return true;
        if (!group_ || !group_->failed.load()) return false;
        Health::fail();
        return true;
    }
    void fail() noexcept {
        if (group_) group_->failed.store(true);
        Health::fail();
    }
    // A VST2 client already spent this period's allowance on a late ACK.
    // Avoid a second wait on the same absent worker in the same graph.
    // Allow subsequent cycles even if the late slot is removed or bypassed.
    void late(int64_t allowance) noexcept {
        if (group_) group_->skip_until.store(monotonic_ns() + allowance/2);
    }
    bool defer() const noexcept {
        if (!group_) return false;
        const auto limit = group_->skip_until.load();
        return limit && monotonic_ns() < limit;
    }
};
}
