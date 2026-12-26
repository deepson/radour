// SPDX-License-Identifier: GPL-3.0-or-later
// Private LV2 probe. Advertise the actual latency through an output control.
#include <lv2/core/lv2.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    float *in, *out, *latency, *enabled;
    float history[37];
    unsigned cursor;
} Delay;

static LV2_Handle create(const LV2_Descriptor* d, double rate, const char* dir, const LV2_Feature* const* features) {
    return calloc(1, sizeof(Delay));
}
static void connect_port(LV2_Handle handle, uint32_t port, void* data) {
    Delay* d = handle;
    if (port == 0) d->in = data;
    if (port == 1) d->out = data;
    if (port == 2) d->latency = data;
    if (port == 3) d->enabled = data;
}
static void activate(LV2_Handle handle) {
    Delay* d = handle;
    memset(d->history, 0, sizeof(d->history));
    d->cursor = 0;
}
static void run(LV2_Handle handle, uint32_t n) {
    Delay* d = handle;
    *d->latency = 37;
    for (uint32_t i = 0; i < n; ++i) {
        float old = d->history[d->cursor];
        d->history[d->cursor] = d->in[i];
        d->out[i] = *d->enabled > 0.5f ? -old : old;
        d->cursor = (d->cursor + 1) % 37;
    }
}
LV2_SYMBOL_EXPORT const LV2_Descriptor* lv2_descriptor(uint32_t index) {
    static const LV2_Descriptor plugin = {
        "urn:dawlab:latency-inverter", create, connect_port, activate, run, NULL, free, NULL
    };
    return index == 0 ? &plugin : NULL;
}
