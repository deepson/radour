// SPDX-License-Identifier: GPL-3.0-or-later
// Only run on the known EQ10Q fixture verified in test_eq10q.py.
#include <lilv/lilv.h>
#include <assert.h>
#include <math.h>
#include <stdio.h>

enum { N = 128 };

static void
convert(LilvWorld* world, const char* id, float* a, float* b, float* x, float* y)
{
    LilvNode* uri = lilv_new_uri(world, id);
    const LilvPlugin* plugin = lilv_plugins_get_by_uri(lilv_world_get_all_plugins(world), uri);
    assert(plugin && lilv_plugin_get_num_ports(plugin) == 16);
    LilvInstance* instance = lilv_plugin_instantiate(plugin, 48000, NULL);
    assert(instance);
    float controls[12] = {0};
    lilv_instance_connect_port(instance, 0, a);
    lilv_instance_connect_port(instance, 1, b);
    lilv_instance_connect_port(instance, 2, x);
    lilv_instance_connect_port(instance, 3, y);
    for (unsigned i = 0; i < 12; ++i) {
        lilv_instance_connect_port(instance, i + 4, &controls[i]);
    }
    lilv_instance_activate(instance);
    lilv_instance_run(instance, N);
    lilv_instance_deactivate(instance);
    lilv_instance_free(instance);
    lilv_node_free(uri);
}

int
main(void)
{
    LilvWorld* world = lilv_world_new();
    lilv_world_load_all(world);
    const LilvPlugins* plugins = lilv_world_get_all_plugins(world);
    LILV_FOREACH(plugins, i, plugins) {
        const LilvPlugin* plugin = lilv_plugins_get(plugins, i);
        assert(lilv_plugin_verify(plugin));
        puts(lilv_node_as_uri(lilv_plugin_get_uri(plugin)));
    }
    float l[N], r[N], mid[N], side[N], left[N], right[N];
    for (unsigned i = 0; i < N; ++i) {
        l[i] = ((int)(i % 7) - 3) / 8.0f;
        r[i] = ((int)(i % 5) - 2) / 8.0f;
    }
    convert(world, "http://eq10q.sourceforge.net/matrix_lr2ms", l, r, mid, side);
    convert(world, "http://eq10q.sourceforge.net/matrix_ms2lr", mid, side, left, right);
    for (unsigned i = 0; i < N; ++i) {
        assert(fabsf(left[i] - l[i]) < 1e-5f && fabsf(right[i] - r[i]) < 1e-5f);
        if (l[i] == r[i]) {
            assert(fabsf(side[i]) < 1e-5f);
        }
    }
    lilv_world_free(world);
    return 0;
}
