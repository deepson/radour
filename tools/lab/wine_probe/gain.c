/* SPDX-License-Identifier: GPL-3.0-or-later
 * Stereo VST2 fixture. The ABI is the project's own GPL VeSTige header.
 * No SDK, UI, host I/O, allocation, registry access or per-buffer locks.
 */
#include "ardour/vestige/vestige.h"
#include <stddef.h>
#include <stdatomic.h>

#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#else
#define EXPORT __attribute__((visibility("default")))
#endif

enum { slots = 16, param_label = 6, param_display = 7 };
typedef struct {
    AEffect effect;
    /* VeSTige ends at processReplacing. Leave the double callback and the
     * reserved VST 2.4 tail empty, before any private instance storage. */
    void (*double_process)(AEffect *, double **, double **, int);
    unsigned char reserved[56];
} Descriptor;

typedef struct {
    Descriptor descriptor;
    _Atomic unsigned claimed;
    _Atomic float gain;
} Instance;

_Static_assert(offsetof(AEffect, processReplacing) == (sizeof(void *) == 8 ? 120 : 80), "VST ABI");
_Static_assert(sizeof(Descriptor) == (sizeof(void *) == 8 ? 192 : 144), "VST 2.4 layout");
_Static_assert(ATOMIC_INT_LOCK_FREE == 2 && __atomic_always_lock_free(sizeof(float), 0), "atomics");
static Instance pool[slots];

static float get(AEffect *effect, int index) {
    Instance *self = (Instance *)effect;
    return index == 0 ? atomic_load_explicit(&self->gain, memory_order_relaxed) : 0.0f;
}

static void set(AEffect *effect, int index, float value) {
    if (index == 0 && value >= 0.0f && value <= 1.0f) {
        Instance *self = (Instance *)effect;
        atomic_store_explicit(&self->gain, value, memory_order_relaxed);
    }
}

static void replace(AEffect *effect, float **input, float **output, int frames) {
    const float gain = get(effect, 0);
    for (int ch = 0; ch < 2; ++ch) {
        if (gain == 1.0f) {
            /* Preserve signed zero, NaN payloads and subnormals, including
             * when the host enables denormals-are-zero. */
            if (input[ch] != output[ch]) {
                for (int i = 0; i < frames; ++i)
                    __builtin_memcpy(output[ch] + i, input[ch] + i, sizeof(float));
            }
        } else {
            for (int i = 0; i < frames; ++i)
                output[ch][i] = input[ch][i] * gain;
        }
    }
}

static void accumulate(AEffect *effect, float **input, float **output, int frames) {
    const float gain = get(effect, 0);
    for (int ch = 0; ch < 2; ++ch)
        for (int i = 0; i < frames; ++i)
            output[ch][i] += input[ch][i] * gain;
}

static intptr_t text(void *ptr, const char *label) {
    if (!ptr) return 0;
    char *out = ptr;
    do { *out++ = *label; } while (*label++);
    return 1;
}

static intptr_t dispatch(AEffect *effect, int opcode, int index, intptr_t value,
                         void *ptr, float opt) {
    (void)opt;
    switch (opcode) {
    case effClose:
        atomic_store_explicit(&((Instance *)effect)->claimed, 0, memory_order_release);
        return 1;
    case effOpen: case effSetSampleRate: case effSetBlockSize:
    case effMainsChanged: case effStartProcess: case effStopProcess:
        return 1;
    case effSetProgram: return value == 0;
    case effGetProgram: return 0;
    case effGetProgramName: return text(ptr, "Default");
    case effGetVendorString: return text(ptr, "DAW Lab");
    case effGetProductString: case effGetEffectName: return text(ptr, "Lab Gain Probe");
    case effGetVendorVersion: return 1;
    case effGetVstVersion: return 2400;
    case effGetPlugCategory: return kPlugCategEffect;
    case effCanBeAutomated: return index == 0;
    case effGetParamName: return index == 0 && text(ptr, "Gain");
    case param_label: return index == 0 && text(ptr, "x");
    case param_display: {
        if (index != 0) return 0;
        int n = (int)(get(effect, 0) * 1000.0f + 0.5f);
        char s[] = {'0' + n / 1000, '.', '0' + n / 100 % 10, '0' + n / 10 % 10, '0' + n % 10, 0};
        return text(ptr, s);
    }
    default: return 0;
    }
}

EXPORT AEffect *VSTPluginMain(audioMasterCallback host) {
    if (!host || host(NULL, audioMasterVersion, 0, 0, NULL, 0.0f) < 2400) return NULL;
    for (int i = 0; i < slots; ++i) {
        Instance *self = pool + i;
        unsigned available = 0;
        if (!atomic_compare_exchange_strong_explicit(&self->claimed, &available, 1,
                                                      memory_order_acquire, memory_order_relaxed))
            continue;
        atomic_store_explicit(&self->gain, 1.0f, memory_order_relaxed);
        self->descriptor.effect = (AEffect){
            .magic = kEffectMagic, .dispatcher = dispatch, .process = accumulate,
            .setParameter = set, .getParameter = get, .numPrograms = 1, .numParams = 1,
            .numInputs = 2, .numOutputs = 2, .flags = effFlagsCanReplacing,
            .unkown_float = 1.0f, .uniqueID = CCONST('L', 'G', 'p', '1'),
            .version = 1, .processReplacing = replace
        };
        return &self->descriptor.effect;
    }
    return NULL;
}
