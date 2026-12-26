/* SPDX-License-Identifier: GPL-3.0-or-later
 * Fixed, freestanding Gain throughput probe. No command line or search path.
 * Wire format: L/W/D barriers, then little-endian ticks + float32 reference banks.
 */
#ifdef _WIN32
# define WIN32_LEAN_AND_MEAN
# include <windows.h>
#else
# define _POSIX_C_SOURCE 200809L
# include <dlfcn.h>
# include <stdlib.h>
# include <time.h>
# include <unistd.h>
#endif
#include "ardour/vestige/vestige.h"

enum { frames = 128, slots = 4, banks = 17, cycles = 8192, calibration = 256 };
typedef AEffect *(*entry_fn)(audioMasterCallback);
typedef float Stereo[2][frames];
static AEffect *fx[slots];
static Stereo input[banks], output[2], saved[banks];
static float restored[slots];
static uint64_t timing[cycles], timer_cost[calibration];
static uint64_t frequency;
static int rendering;

#ifdef _WIN32
static void fail(void) { ExitProcess(91); }
static uint64_t now(void) {
    LARGE_INTEGER tick;
    if (!QueryPerformanceCounter(&tick)) fail();
    return (uint64_t)tick.QuadPart;
}
static void emit(const void *src, unsigned len) {
    const unsigned char *p = src;
    while (len) {
        DWORD n;
        if (!WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), p, len, &n, NULL) || !n) fail();
        len -= n;
        p += n;
    }
}
static void ack(void) {
    char c;
    DWORD n;
    if (!ReadFile(GetStdHandle(STD_INPUT_HANDLE), &c, 1, &n, NULL) || n != 1 || c != '!') fail();
}
static void check_path(HMODULE module, const wchar_t *expected) {
    wchar_t current[MAX_PATH];
    DWORD length = GetModuleFileNameW(module, current, MAX_PATH);
    if (!length || length >= MAX_PATH || lstrcmpiW(current, expected)) fail();
}
#else
static void fail(void) { _exit(91); }
static uint64_t now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) fail();
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
static void emit(const void *src, unsigned len) {
    const unsigned char *p = src;
    while (len) {
        ssize_t n = write(1, p, len);
        if (n <= 0) fail();
        len -= (unsigned)n;
        p += n;
    }
}
static void ack(void) {
    char c;
    if (read(0, &c, 1) != 1 || c != '!') fail();
}
#endif

static intptr_t callback(AEffect *fx_, int opcode, int index, intptr_t value, void *ptr, float opt) {
    (void)fx_; (void)index; (void)value; (void)opt;
    switch (opcode) {
    case audioMasterVersion: return 2400;
    case audioMasterGetSampleRate: return 48000;
    case audioMasterGetBlockSize: return frames;
    case audioMasterGetCurrentProcessLevel: return rendering ? 2 : 1;
    case audioMasterWillReplaceOrAccumulate: return 1;
    case audioMasterGetProductString:
    case audioMasterGetVendorString:
        if (!ptr) return 0;
        __builtin_memcpy(ptr, "DAW Lab", 8);
        return 1;
    default: return 0;
    }
}

static void open_chain(entry_fn entry) {
    for (int k = 0; k < slots; ++k) {
        AEffect *f = fx[k] = entry(callback);
        if (!f || f->magic != kEffectMagic || f->uniqueID != CCONST('L','G','p','1')
            || f->numParams != 1 || f->numInputs != 2 || f->numOutputs != 2
            || !f->dispatcher || !f->processReplacing || !f->getParameter || !f->setParameter
            || (f->flags & effFlagsHasEditor)) fail();
        f->dispatcher(f, effOpen, 0, 0, NULL, 0);
        f->dispatcher(f, effSetSampleRate, 0, 0, NULL, 48000);
        f->dispatcher(f, effSetBlockSize, 0, frames, NULL, 0);
        f->dispatcher(f, effMainsChanged, 0, 1, NULL, 0);
        f->dispatcher(f, effStartProcess, 0, 0, NULL, 0);
        if (f->getParameter(f, 0) != 1.0f) fail();
        f->setParameter(f, 0, (k & 1) ? 1.0f : 0.5f);
    }
    for (int k = 0; k < slots; ++k) {
        restored[k] = fx[k]->getParameter(fx[k], 0);
        if (restored[k] != ((k & 1) ? 1.0f : 0.5f)) fail();
    }
}

static void close_chain(void) {
    for (int k = slots - 1; k >= 0; --k) {
        AEffect *f = fx[k];
        f->dispatcher(f, effStopProcess, 0, 0, NULL, 0);
        f->dispatcher(f, effMainsChanged, 0, 0, NULL, 0);
        f->dispatcher(f, effClose, 0, 0, NULL, 0);
    }
}

static uint64_t render(int bank, int save) {
    float *in[2] = {input[bank][0], input[bank][1]};
    rendering = 1;
    uint64_t start = now();
    for (int k = 0; k < slots; ++k) {
        float *out[2] = {output[k & 1][0], output[k & 1][1]};
        fx[k]->processReplacing(fx[k], in, out, frames);
        in[0] = out[0];
        in[1] = out[1];
    }
    uint64_t end = now();
    rendering = 0;
    if (end < start) fail();
    for (int c = 0; c < 2; ++c) {
        for (int i = 0; i < frames; ++i) {
            float expected = input[bank][c][i] * .25f;
            if (__builtin_memcmp(&expected, in[c] + i, sizeof(float))) fail();
            if (save) saved[bank][c][i] = in[c][i];
        }
    }
    return end - start;
}

static void benchmark(entry_fn entry) {
    if (!entry || !frequency) fail();
    for (int b = 0; b < banks; ++b)
        for (int c = 0; c < 2; ++c)
            for (int i = 0; i < frames; ++i)
                input[b][c][i] = ((73 * (i + frames*c) + 59*b + 31*c) % 1023 - 511) / 512.0f;
    open_chain(entry);
    close_chain();
    open_chain(entry);
    for (int i = 0; i < calibration; ++i) {
        uint64_t t = now();
        timer_cost[i] = now() - t;
    }
    emit("L", 1); ack();
    for (int i = 0; i < 32; ++i) render(i % banks, 0);
    emit("W", 1); ack();
    uint64_t start = now();
    for (int i = 0; i < cycles; ++i) timing[i] = render(i % banks, i < banks);
    uint64_t elapsed = now() - start;
    emit("D", 1); ack();
    emit(&frequency, sizeof(frequency));
    emit(&elapsed, sizeof(elapsed));
    emit(restored, sizeof(restored));
    emit(saved, sizeof(saved));
    emit(timer_cost, sizeof(timer_cost));
    emit(timing, sizeof(timing));
    close_chain();
}

#ifdef _WIN32
void ProbeMain(void) {
    static const wchar_t plugin[] = L"Z:\\probe\\fixture\\Gain.dll";
    check_path(NULL, L"Z:\\probe\\Direct.exe");
    LARGE_INTEGER rate;
    if (!QueryPerformanceFrequency(&rate)) fail();
    frequency = (uint64_t)rate.QuadPart;
    HMODULE handle = LoadLibraryExW(plugin, NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!handle) fail();
    check_path(handle, plugin);
    union { FARPROC fn; entry_fn entry; } symbol;
    symbol.fn = GetProcAddress(handle, "VSTPluginMain");
    benchmark(symbol.entry);
    if (!FreeLibrary(handle)) fail();
    ExitProcess(0);
}
#else
int main(void) {
# ifdef LAB_BREAKDOWN_BRIDGE
    const char *path = "/probe/wrappers/Gain.so";
# else
    const char *path = "./ProbeNative.so";
# endif
    frequency = 1000000000;
    void *handle = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!handle) fail();
    benchmark((entry_fn)dlsym(handle, "VSTPluginMain"));
    return dlclose(handle) ? 91 : 0;
}
#endif
