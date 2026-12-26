/* SPDX-License-Identifier: GPL-3.0-or-later
 * Separate DSP, UI marker and dynamic-manifest marker for headless tests.
 */
#include <lv2/core/lv2.h>
#include "test_guard_vst3_trace.h"

#if defined(TEST_MANIFEST)
#include <lv2/dynmanifest/dynmanifest.h>

__attribute__((constructor)) static void loaded(void) { trace_guard("manifest.dso"); }
int lv2_dyn_manifest_open(LV2_Dyn_Manifest_Handle* handle, const LV2_Feature* const* features)
{
    (void)features;
    trace_guard("manifest.open");
    static int token;
    *handle = &token;
    return 0;
}

int lv2_dyn_manifest_get_subjects(LV2_Dyn_Manifest_Handle handle, FILE* fp)
{
    (void)handle;
    (void)fp;
    trace_guard("manifest.subjects");
    return 0; /* Deliberately advertise no extra plugins. */
}

int lv2_dyn_manifest_get_data(LV2_Dyn_Manifest_Handle handle, FILE* fp, const char* uri)
{
    (void)handle;
    (void)fp;
    (void)uri;
    return 1;
}

void lv2_dyn_manifest_close(LV2_Dyn_Manifest_Handle handle) { (void)handle; }

#elif defined(TEST_UI)
#include <lv2/ui/ui.h>
__attribute__((constructor)) static void loaded(void) { trace_guard("ui.dso"); }
LV2_SYMBOL_EXPORT const LV2UI_Descriptor* lv2ui_descriptor(uint32_t index)
{
    (void)index;
    trace_guard("ui.descriptor");
    return NULL; /* No GUI, even if queried unexpectedly. */
}

#else
typedef struct { float* ports[5]; } Gain;
__attribute__((constructor)) static void loaded(void) { trace_guard("lv2.dso"); }

static LV2_Handle instantiate(const LV2_Descriptor* desc, double rate, const char* bundle,
                              const LV2_Feature* const* features)
{
    (void)desc;
    (void)rate;
    (void)bundle;
    (void)features;
    trace_guard("lv2.create");
    return calloc(1, sizeof(Gain));
}

static void connect_port(LV2_Handle handle, uint32_t port, void* data)
{
    if (port < 5) ((Gain*)handle)->ports[port] = data;
}

static void run(LV2_Handle handle, uint32_t count)
{
    float** p = ((Gain*)handle)->ports;
    if (!count) return;
    const float gain = *p[4];
    for (unsigned ch = 0; ch < 2; ++ch)
        for (uint32_t i = 0; i < count; ++i)
            p[2 + ch][i] = gain * p[ch][i];
}

LV2_SYMBOL_EXPORT const LV2_Descriptor* lv2_descriptor(uint32_t index)
{
    static const LV2_Descriptor descriptor = {
        "urn:dawlab:guard-lv2", instantiate, connect_port, NULL, run, NULL, free, NULL
    };
    return index == 0 ? &descriptor : NULL;
}
#endif
