// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-05/06/15. DAW Lab's per-module entry points. ABI and lifetime adapted
// from yabridge, Copyright (C) 2020-2026 Robbert van der Helm.
// https://github.com/robbert-vdh/yabridge/tree/7529c2d67330f7507649e903ce90782b58153a95/src/chainloader
// Each verified module gets its own instance, bound to the exact runtime that
// was used for scanning. No search in LD_LIBRARY_PATH, HOME or system bridges.
#include <dlfcn.h>
#include <cstdlib>
#include <cstdint>
#include <mutex>
#include <string>
namespace {
std::mutex guard;
void* library;
std::string location;
bool bind_runtime(const char* suffix) {
    if (library) return true;
    Dl_info info{};
    auto dir = std::getenv("DAWLAB_HOST_DIR");
    if (!dir || dir[0]!='/' || !dladdr(&library,&info) || !info.dli_fname || info.dli_fname[0]!='/') return false;
    location = info.dli_fname;
    // Keep the DSP threads and shared runtime alive until process exit.
    library = dlopen((std::string(dir)+"/dawlab-"+suffix+".so").c_str(), RTLD_NOW|RTLD_LOCAL|RTLD_NODELETE);
    return library != nullptr;
}
template<class F> F symbol(const char* name) { return reinterpret_cast<F>(dlsym(library,name)); }
#ifdef HOST_VST3
unsigned users;
void* instance;
void (*release)(void*);
void* (*factory)(void*);
#endif
}
// Compatibility marker for the restartComponent handling in libardour.
extern "C" const char* yabridge_version() {
    auto version = library ? symbol<const char*(*)()>("dawlab_v1_version") : nullptr;
    return version ? version() : nullptr;
}
#ifdef HOST_VST3
extern "C" bool ModuleEntry(void*) {
    std::lock_guard<std::mutex> lock(guard);
    if (!users) {
        if (!bind_runtime("vst3")) return false;
        auto create = symbol<void*(*)(const char*)>("dawlab_v1_module_init");
        release = symbol<decltype(release)>("dawlab_v1_module_free");
        factory = symbol<decltype(factory)>("dawlab_v1_module_get_plugin_factory");
        if (!create || !release || !factory || !(instance=create(location.c_str()))) return false;
    }
    ++users;
    return true;
}
extern "C" bool ModuleExit() {
    std::lock_guard<std::mutex> lock(guard);
    if (!users) return false;
    if (!--users) { release(instance); instance=nullptr; }
    return true;
}
extern "C" void* GetPluginFactory() { return instance ? factory(instance) : nullptr; }
#else
using Callback = intptr_t (*)(void*,int32_t,int32_t,intptr_t,void*,float);
extern "C" void* VSTPluginMain(Callback cb) {
    std::lock_guard<std::mutex> lock(guard);
    if (!cb || !bind_runtime("vst2")) return nullptr;
    auto create = symbol<void*(*)(Callback,const char*)>("dawlab_v1_plugin_init");
    return create ? create(cb,location.c_str()) : nullptr;
}
#endif
