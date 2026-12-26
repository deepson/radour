// SPDX-License-Identifier: GPL-3.0-or-later
// A synthetic stand-in for the editor. No device or session is opened.
#include <lilv/lilv.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int
main(int argc, char** argv)
{
    assert(argc == 2 && !strcmp(argv[1], "argument with spaces"));
    assert(!strstr(getenv("PATH"), "/extensions/"));
    assert(!strstr(getenv("LD_LIBRARY_PATH"), "/extensions/"));
    assert(!strstr(getenv("GTK_PATH"), "/extensions/"));
    assert(!strcmp(getenv("LV2_PATH"), getenv("EXPECTED_LV2_PATH")));

    LilvWorld* world = lilv_world_new();
    lilv_world_load_all(world);
    LilvNode* uri = lilv_new_uri(world, "urn:org.dawlab.Studio:Gain");
    const LilvPlugins* plugins = lilv_world_get_all_plugins(world);
    const LilvPlugin* plugin = lilv_plugins_get_by_uri(plugins, uri);
    if (getenv("EXPECT_GAIN")) {
        assert(plugin && lilv_plugin_verify(plugin));
        assert(lilv_plugin_get_num_ports(plugin) == 3);
        LilvInstance* instance = lilv_plugin_instantiate(plugin, 48000, NULL);
        assert(instance);
        float input[] = {-1.0f, 0.0f, 0.25f};
        float output[3] = {0};
        float gain = 0.5f;
        lilv_instance_connect_port(instance, 0, input);
        lilv_instance_connect_port(instance, 1, output);
        lilv_instance_connect_port(instance, 2, &gain);
        lilv_instance_activate(instance);
        lilv_instance_run(instance, 3);
        assert(output[0] == -0.5f && output[1] == 0.0f && output[2] == 0.125f);
        lilv_instance_deactivate(instance);
        lilv_instance_free(instance);
    } else {
        assert(!plugin);
    }
    lilv_node_free(uri);
    lilv_world_free(world);
    return 0;
}
