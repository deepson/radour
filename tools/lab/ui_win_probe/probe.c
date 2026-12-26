/* SPDX-License-Identifier: GPL-3.0-or-later
 * Stereo gain and instance pool adapted from tools/lab/wine_probe/gain.c.
 * Only the Win64 build has an editor. The native test links the same core
 * directly and replaces the window operations with test doubles.
 */
#include "ardour/vestige/vestige.h"
#include "layout.h"
#include <stddef.h>
#include <stdatomic.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#define EXPORT __declspec(dllexport)
#else
#define EXPORT
#endif

enum { slots = 16, param_label = 6, param_display = 7, get_chunk = 23, set_chunk = 24,
       program_chunks = 1 << 5, probe_id = CCONST('L', 'C', 'k', '1') };
typedef struct { int16_t top, left, bottom, right; } EditorRect;
typedef struct { uint32_t tag, bits, inverted; } State;
typedef struct {
    AEffect effect;
    void (*double_process)(AEffect *, double **, double **, int);
    unsigned char reserved[56];
} Descriptor;

typedef struct {
    Descriptor descriptor;
    _Atomic unsigned claimed;
    _Atomic float gain;
    audioMasterCallback host;
    State state;
    EditorRect rect;
    Pointer mouse;
#ifdef _WIN32
    HWND window;
    ATOM klass;
    float painted;
    int refused;
#endif
} Instance;

_Static_assert(offsetof(AEffect, processReplacing) == 120 && sizeof(Descriptor) == 192, "64-bit VST2 ABI");
_Static_assert(sizeof(State) == 12 && sizeof(float) == 4 && sizeof(EditorRect) == 8, "fixture ABI");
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

static intptr_t save(Instance *s, void *out) {
    if (!out) return 0;
    float gain = get(&s->descriptor.effect, 0);
    uint32_t bits;
    __builtin_memcpy(&bits, &gain, 4);
    s->state = (State){0x31434c44u, bits, ~bits}; /* DLC1, little endian */
    *(void **)out = &s->state;
    return sizeof(State);
}

static intptr_t restore(Instance *s, const void *data, intptr_t size) {
    if (!data || size != sizeof(State)) return 0;
    State state;
    __builtin_memcpy(&state, data, sizeof(state));
    if (state.tag != 0x31434c44u || state.bits != ~state.inverted) return 0;
    float gain;
    __builtin_memcpy(&gain, &state.bits, 4);
    if (!(gain >= 0.0f && gain <= 1.0f)) return 0;
    set(&s->descriptor.effect, 0, gain);
    return 1;
}

static int activate(Instance *s, int id) {
    AEffect *fx = &s->descriptor.effect;
    if (id == RESIZE) {
        EditorRect old = s->rect;
        s->rect = old.right == WIDTH ? (EditorRect){0, 0, LARGE_H, LARGE_W}
                                     : (EditorRect){0, 0, HEIGHT, WIDTH};
        if (!s->host(fx, audioMasterSizeWindow, s->rect.right, s->rect.bottom, NULL, 0)) {
            s->rect = old;
            return 0;
        }
        return 1;
    }
    if (id < QUARTER || id > UNITY) return 0;
    float v = (id + 1) * 0.25f;
    s->host(fx, audioMasterBeginEdit, 0, 0, NULL, 0);
    set(fx, 0, v);
    s->host(fx, audioMasterAutomate, 0, 0, NULL, v);
    s->host(fx, audioMasterEndEdit, 0, 0, NULL, 0);
    return 1;
}

#ifdef _WIN32
#include "editor_win32.h"
#elif defined(PROBE_LOGIC_TEST)
static int editor_open(Instance *, void *);
static int editor_close(Instance *);
static void editor_idle(Instance *);
#else
#error Only Win64 and native logic tests are supported
#endif

static intptr_t dispatch(AEffect *effect, int opcode, int index, intptr_t value,
                         void *ptr, float opt) {
    Instance *s = (Instance *)effect;
    (void)opt;
    switch (opcode) {
    case effEditGetRect:
        if (!ptr) return 0;
        *(EditorRect **)ptr = &s->rect;
        return 1;
    case effEditOpen: return ptr && editor_open(s, ptr);
    case effEditClose: return editor_close(s);
    case effEditIdle: editor_idle(s); return 0;
    case get_chunk: return (index == 0 || index == 1) ? save(s, ptr) : 0;
    case set_chunk: return (index == 0 || index == 1) ? restore(s, ptr, value) : 0;
    case effClose:
        if (!editor_close(s)) return 0;
        atomic_store_explicit(&s->claimed, 0, memory_order_release);
        return 1;
    case effOpen: case effSetSampleRate: case effSetBlockSize:
    case effMainsChanged: case effStartProcess: case effStopProcess:
        return 1;
    case effSetProgram: return value == 0;
    case effGetProgram: return 0;
    case effGetProgramName: return text(ptr, "Default");
    case effGetVendorString: return text(ptr, "DAW Lab");
    case effGetProductString: case effGetEffectName: return text(ptr, "Lab Click Probe");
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
        self->host = host;
        self->rect = (EditorRect){0, 0, HEIGHT, WIDTH};
        self->mouse = (Pointer){.pressed = NONE};
        self->descriptor = (Descriptor){0};
        self->descriptor.effect = (AEffect){
            .magic = kEffectMagic, .dispatcher = dispatch, .process = accumulate,
            .setParameter = set, .getParameter = get, .numPrograms = 1, .numParams = 1,
            .numInputs = 2, .numOutputs = 2, .flags = effFlagsCanReplacing | effFlagsHasEditor | program_chunks,
            .unkown_float = 1.0f, .uniqueID = probe_id,
            .version = 1, .processReplacing = replace
        };
        return &self->descriptor.effect;
    }
    return NULL;
}
