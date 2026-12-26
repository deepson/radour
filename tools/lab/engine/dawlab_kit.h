// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <filesystem>

// HOST-04. DSP and both editor processes must pick the same adjacent kit.
// Only these tested layouts qualify. Never look in the current directory,
// mix files from different installations or follow a replaced kit root.
inline std::filesystem::path dawlab_kit (std::filesystem::path const& host)
{
    namespace fs = std::filesystem;
    if (!host.is_absolute () || host.parent_path ().filename ()!="GPUI") return {};
    for (auto name : {"DAW-Lab-Linux-67","DAW-Lab-Linux-66","DAW-Lab-Linux-65"}) {
        auto root = host.parent_path ().parent_path () / name;
        std::error_code ec;
        auto status = fs::symlink_status (root,ec);
        if (status.type ()==fs::file_type::not_found) continue;
        if (ec || !fs::is_directory (status) || fs::canonical (root,ec)!=root || ec) return {};
        return root;
    }
    return {};
}
