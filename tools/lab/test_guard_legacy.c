/* SPDX-License-Identifier: GPL-3.0-or-later
 * Native Linux only. Observe module loading and VST2 instantiation separately.
 * The project's open gain fixture supplies the DSP and parameter state.
 */
#include <stdio.h>
#include <unistd.h>
#define VSTPluginMain legacy_gain
#include "gain.c"
#undef VSTPluginMain

__attribute__((constructor))
static void loaded(void)
{
    fputs("LEGACY_PROBE_DSO\n", stderr);
}

__attribute__((destructor))
static void unloaded(void)
{
    fputs("LEGACY_PROBE_UNLOAD\n", stderr);
}

static intptr_t programs(AEffect *effect, int opcode, int index, intptr_t value,
                         void *ptr, float opt)
{
    static const float gains[] = {0.125f, 0.5f, 0.875f};
    switch (opcode) {
    case effOpen: fputs("LEGACY_PROBE_OPEN\n", stderr); break;
    case effClose: fputs("LEGACY_PROBE_CLOSE\n", stderr); break;
    case effSetProgram:
        if (value < 0 || value >= effect->numPrograms) return 0;
        *(int *)effect->user = (int)value;
        set(effect, 0, gains[value]);
        return 1;
    case effGetProgram:
        return *(int *)effect->user;
    case 29: /* effGetProgramNameIndexed */
        fprintf(stderr, "LEGACY_PROBE_PROGRAM_%d\n", index);
        if (index == 0) return text(ptr, "Soft voice");
        if (index == 1) return text(ptr, "Clear voice");
        return 0;
    }
    return dispatch(effect, opcode, index, value, ptr, opt);
}

EXPORT AEffect *VSTPluginMain(audioMasterCallback host)
{
    fputs("LEGACY_PROBE_FACTORY\n", stderr);
    if (host && host(NULL, audioMasterCurrentId, 0, 0, NULL, 0) == CCONST('L', 'G', 'p', '1'))
        fputs("LEGACY_PROBE_ID\n", stderr);
    if (access("/test/refuse-factory", F_OK) == 0) {
        fputs("LEGACY_PROBE_REFUSED\n", stderr);
        return NULL;
    }
    /* No allocated state or live instance for either invalid descriptor. */
    static AEffect bad_magic = { .dispatcher = programs };
    static AEffect no_dispatch = { .magic = kEffectMagic };
    if (access("/test/bad-magic", F_OK) == 0) {
        fputs("LEGACY_PROBE_BAD_MAGIC\n", stderr);
        return &bad_magic;
    }
    if (access("/test/no-dispatch", F_OK) == 0) {
        fputs("LEGACY_PROBE_NO_DISPATCH\n", stderr);
        return &no_dispatch;
    }
    AEffect *effect = legacy_gain(host);
    if (effect) {
        static int selected[slots];
        effect->user = &selected[(Instance *)effect - pool];
        *(int *)effect->user = 0;
        effect->dispatcher = programs;
        effect->numPrograms = 3; /* Two names and one host-generated fallback. */
    }
    return effect;
}
