// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-04/14. Keep the public LV2 URI, port numbers, presets and parameter
// automation in libardour. Only the engine's private manifest tree changes.
#include "native_ace.h"
static NativeAce::Status native_audio;
static fs::path native_data;

static void capture_native_env () {
    if (auto p=getenv ("DAWLAB_HOST_DATA_HOME"); p && *p && fs::path (p).is_absolute ())
        native_data=p;
    else native_data=wine_data;
}

static fs::path native_bank (fs::path host, fs::path source, fs::path profile) {
    if (native_data.empty () || bridge_settings (native_data).value ("isolate_reverb",Json (false))!=true)
        return source;
    auto worker=host/"dawlab-native-worker", proxy=host/"dawlab-ace.so";
    require (fs::is_regular_file (worker) && access (worker.c_str (),X_OK)==0 &&
        fs::is_regular_file (proxy),"native_host_missing");
    auto bundle=source/"a-reverb.lv2", root=profile/"native", target=root/"a-reverb.lv2";
    require (fs::is_regular_file (bundle/"a-reverb.so") && fs::create_directory (root) &&
        fs::create_directory (target),"native_host_missing");
    for (auto const& entry:fs::directory_iterator (source)) {
        auto path=entry.path ();
        if (path!=bundle && path.extension ()==".lv2" && entry.is_directory ())
            fs::create_directory_symlink (path,root/path.filename ());
    }
    for (auto name:{"manifest.ttl","a-reverb.ttl"}) fs::copy_file (bundle/name,target/name);
    fs::create_symlink (proxy,target/"a-reverb.so");
    // Keep counters alive until export publication, including after teardown
    // of the last instance. This process only hosts one session.
    auto module=dlopen (proxy.c_str (),RTLD_LOCAL|RTLD_NOW);
    auto setup=module ? reinterpret_cast<NativeAce::Setup> (dlsym (module,"dawlab_configure_ace")) : nullptr;
    native_audio.live=windows_live;
    require (setup && setup (NativeAce::version,&native_audio),"native_host_missing");
    native_audio.enabled=true;
    return root;
}

static void report_native_audio (Json& result) {
    if (!native_audio.enabled) return;
    result["native_audio"]={{"instances",native_audio.instances.load ()},{"late",native_audio.late.load ()},
        {"skipped",native_audio.skipped.load ()},{"failed",native_audio.failed.load ()}};
}

static bool native_host_failed () {
    return native_audio.enabled &&
        (native_audio.failed.load () || (!native_audio.live && native_audio.skipped.load ()));
}
