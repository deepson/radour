// SPDX-License-Identifier: GPL-3.0-or-later
#include "../../libs/ardour/lv2_search_path.h"
#include <cassert>
#include <fstream>
#include <filesystem>
#include <glib.h>

int main () {
    namespace fs = std::filesystem;
    const auto previous=fs::current_path ();
    gchar* tmp=g_dir_make_tmp ("lv2-world-XXXXXX",nullptr);
    assert (tmp);
    fs::current_path (tmp);
    fs::create_directories ("bank with spaces/synthetic.lv2");
    std::ofstream ("bank with spaces/synthetic.lv2/manifest.ttl")
        << "<urn:dawlab:relative> a <http://lv2plug.in/ns/lv2core#Plugin> .\n";
    for (const std::string path : {"bank with spaces","./bank with spaces::/not-present",":/not-present:bank with spaces:",":","/not-present"}) {
        g_setenv ("LV2_PATH",path.c_str (),true);
        LilvWorld* world=lilv_world_new ();
        DAWLab::resolve_lv2_path (world);
        lilv_world_load_all (world);
        auto uri=lilv_new_uri (world,"urn:dawlab:relative");
        auto plugin=lilv_plugins_get_by_uri (lilv_world_get_all_plugins (world),uri);
        assert (bool (plugin)==(path.find ("bank")!=std::string::npos));
        assert (path==g_getenv ("LV2_PATH"));
        lilv_node_free (uri);
        lilv_world_free (world);
    }
    fs::current_path (previous);
    fs::remove_all (tmp);
    g_free (tmp);
}
