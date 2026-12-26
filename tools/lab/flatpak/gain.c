// SPDX-License-Identifier: GPL-3.0-or-later
#include "lv2.h"
#include <stdlib.h>

typedef struct {
    const float* input;
    float* output;
    const float* gain;
} Gain;

static LV2_Handle
create(const LV2_Descriptor* desc, double rate, const char* path, const LV2_Feature* const* features)
{
    (void)desc;
    (void)rate;
    (void)path;
    (void)features;
    return calloc(1, sizeof(Gain));
}

static void
connect_port(LV2_Handle handle, uint32_t port, void* data)
{
    Gain* self = handle;
    switch (port) {
    case 0: self->input = data; break;
    case 1: self->output = data; break;
    case 2: self->gain = data; break;
    }
}

static void
run(LV2_Handle handle, uint32_t n)
{
    Gain* self = handle;
    const float gain = *self->gain;
    for (uint32_t i = 0; i < n; ++i) {
        self->output[i] = self->input[i] * gain;
    }
}

LV2_SYMBOL_EXPORT const LV2_Descriptor*
lv2_descriptor(uint32_t index)
{
    static const LV2_Descriptor descriptor = {
        .URI = "urn:org.dawlab.Studio:Gain",
        .instantiate = create,
        .connect_port = connect_port,
        .run = run,
        .cleanup = free,
    };
    return index == 0 ? &descriptor : NULL;
}
