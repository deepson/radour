// SPDX-License-Identifier: GPL-3.0-or-later
// Metadata-only substitute for the editor. No DSP, UI or device is started.
#include <lilv/lilv.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int
main(void)
{
    assert(!strstr(getenv("PATH"), "/extensions/"));
    assert(!strstr(getenv("LD_LIBRARY_PATH"), "/extensions/"));
    assert(!strstr(getenv("GTK_PATH"), "/extensions/"));
    assert(!strstr(getenv("VAMP_PATH"), "/extensions/"));
    assert(!strstr(getenv("LV2_PATH"), "untrusted"));
    assert(strstr(getenv("DAWLAB_LOCALEDIR"), "/share/ardour9/locale"));
    assert(!strcmp(getenv("SUIL_MODULE_DIR"), getenv("ARDOUR_DLL_PATH")));
    LilvWorld* world = lilv_world_new();
    lilv_world_load_all(world);
    const LilvPlugins* plugins = lilv_world_get_all_plugins(world);
    LILV_FOREACH(plugins, i, plugins) {
        const LilvPlugin* p = lilv_plugins_get(plugins, i);
        assert(lilv_plugin_verify(p));
        const char* uri = lilv_node_as_uri(lilv_plugin_get_uri(p));
        const char* lib = lilv_node_as_uri(lilv_plugin_get_library_uri(p));
        LilvUIs* uis = lilv_plugin_get_uis(p);
        printf("%s\t%s\t%u\n", uri, lib, lilv_uis_size(uis));
        lilv_uis_free(uis);
    }
    lilv_world_free(world);
    return 0;
}
