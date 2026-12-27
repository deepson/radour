// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-05/06/15. Only a local, opt-in index created by windows_index.py.
// No session or command carries executable paths, Wine variables or XML cache data.
#include <dlfcn.h>
struct WindowsClass {
    bool v3;
    unsigned key;
    PluginInfoPtr info;
};
static std::map<std::string,WindowsClass> windows_classes;
static std::set<std::string> windows_modules;
static fs::path wine_data, wine_prefix, pinned_wine_prefix;
// Never change Wine under a live instance or its undo history.
static bool windows_used=false, windows_live=false;
static std::string wine_generation;
static std::string wine_runtime_identity;

// Query only already-loaded libraries from the application directory. Older
// clients do not expose this optional diagnostic and keep their original ABI.
struct WindowsAudio {
    uint64_t late=0, skipped=0;
    unsigned failed=0;
    bool measured=false;
};
static WindowsAudio query_windows_audio () {
    WindowsAudio result;
    if (!windows_used) return result;
    auto host=fs::canonical ("/proc/self/exe").parent_path ();
    bool missing=false;
    for (auto name : {"dawlab-vst2.so", "dawlab-vst3.so"}) {
        auto module=dlopen ((host/name).c_str (),RTLD_NOLOAD|RTLD_NOW|RTLD_LOCAL);
        if (!module) continue;
        auto failed=reinterpret_cast<unsigned (*)()> (dlsym (module,"dawlab_v1_failed_instances"));
        if (failed) result.failed+=failed ();
        auto counts=reinterpret_cast<void (*)(uint64_t*,uint64_t*)> (dlsym (module,"dawlab_v1_audio_counts"));
        if (counts && failed) {
            uint64_t late=0, skipped=0;
            counts (&late,&skipped);
            result.late+=late;
            result.skipped+=skipped;
            result.measured=true;
        } else missing=true;
        dlclose (module);
    }
    if (missing) result.measured=false;
    return result;
}

static bool windows_host_failed () {
    // Export has a private --verify process. Read fresh counters just before
    // publication even if teardown already retired the failed instance.
    auto audio=query_windows_audio ();
    return audio.failed || (!windows_live && audio.skipped);
}

static void report_windows_audio (Json& result) {
    if (!windows_used) return;
    // Owner-thread only. Neither loader access nor JSON runs in the DSP.
    static gint64 next=0;
    static WindowsAudio audio;
    auto now=g_get_monotonic_time ();
    if (now>=next) {
        next=now+100000;
        audio=query_windows_audio ();
    }
    if (audio.measured)
        result["windows_audio"]={{"late",audio.late},{"skipped",audio.skipped},{"failed",audio.failed}};
}

static void capture_windows_env (bool live) {
    windows_live=live;
    if (auto p=getenv ("DAWLAB_WINDOWS_DATA_HOME"); p && *p && fs::path (p).is_absolute ())
        wine_data=p;
    if (auto p=getenv ("DAWLAB_GPUI_PINNED_PREFIX"); p && *p)
        pinned_wine_prefix=p;
}
static std::string wine_hash (std::string const& text) {
    auto h=g_compute_checksum_for_data (G_CHECKSUM_SHA256,reinterpret_cast<guchar const*> (text.data ()),text.size ());
    std::string value (h); g_free (h);
    return value;
}
static std::string private_data (fs::path const& path, size_t max_size) {
    struct stat s {};
    require (lstat (path.c_str (),&s)==0 && S_ISREG (s.st_mode) && s.st_uid==getuid () &&
        !(s.st_mode & 0022) && s.st_size>0 && uint64_t (s.st_size)<=max_size &&
        fs::canonical (path)==path,"invalid_index");
    std::ifstream f (path);
    std::string bytes (s.st_size,'\0');
    require (bool (f.read (bytes.data (),s.st_size)),"invalid_index");
    return bytes;
}
// Keep the verified scanner module and its .v?i untouched. A live engine
// gets its own adapters, peer links and policy, also for verification/render.
// No shared writable dawlab.toml in another DAW's profile.
static Json bridge_settings (fs::path const& data=wine_data) {
    try {
        auto cfg=Json::parse (private_data (data/"dawlab9/windows/host.json",262144));
        if (!cfg.is_object () || (cfg.contains ("realtime") && !cfg["realtime"].is_boolean ())) return Json::object ();
        auto valid=[](Json const& n) {return n.is_number_unsigned () && n<=2;};
        if (cfg.contains ("group") && !valid (cfg["group"])) return Json::object ();
        if (cfg.contains ("exceptions")) {
            if (!cfg["exceptions"].is_object ()) return Json::object ();
            for (auto const& n:cfg["exceptions"]) if (!valid (n)) return Json::object ();
        }
        return cfg;
    } catch (...) {}
    return Json::object ();
}
// The Python publisher holds gpui-<root>.lock across both renames and all
// recovery. Legacy scan_windows.py locks the scan directory for current.json.
// Readers never create either file or run recovery from the engine.
struct WindowsCatalogConflict {
    const char* message;
};

struct WindowsCatalogRead {
    struct Lease {
        int fd=-1;
        Lease ()=default;
        Lease (Lease const&)=delete;
        Lease& operator= (Lease const&)=delete;
        ~Lease () { if (fd>=0) ::close (fd); }
        void lock () const {
            if (fd>=0 && ::flock (fd,LOCK_SH|LOCK_NB))
                throw WindowsCatalogConflict {"catalog busy"};
        }
        void unlock () const {
            if (fd>=0 && ::flock (fd,LOCK_UN))
                throw WindowsCatalogConflict {"cannot release catalog lock"};
        }
    } selection, legacy;

    struct Name {
        fs::path path;
        struct stat initial {};
        bool present=false;
    };
    std::vector<Name> names;
    fs::path transaction;

    static bool inspect (fs::path const& path, struct stat& info) {
        if (!::lstat (path.c_str (),&info)) return true;
        if (errno==ENOENT) return false;
        throw WindowsCatalogConflict {"catalog inaccessible"};
    }

    bool watch (fs::path const& path, struct stat* info=nullptr) {
        Name name {path};
        name.present=inspect (path,name.initial);
        if (info) *info=name.initial;
        names.push_back (name);
        return name.present;
    }

    bool has_selection_lock () const { return selection.fd>=0; }

    void share (fs::path const& path, Lease& lease, bool directory=false) {
        if (!watch (path)) {
            if (!directory) return;
            throw WindowsCatalogConflict {"catalog changed"};
        }
        auto const& s=names.back ().initial;
        if (!(directory ? S_ISDIR (s.st_mode) : S_ISREG (s.st_mode)) ||
            s.st_uid!=getuid () || (s.st_mode & 0022) || fs::canonical (path)!=path)
            throw WindowsCatalogConflict {"invalid catalog lock"};
        lease.fd=::open (path.c_str (),O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC|(directory ? O_DIRECTORY : 0));
        struct stat actual {};
        if (lease.fd<0 || ::fstat (lease.fd,&actual) || actual.st_dev!=s.st_dev || actual.st_ino!=s.st_ino)
            throw WindowsCatalogConflict {"catalog lock changed"};
        lease.lock ();
    }

    explicit WindowsCatalogRead (fs::path path) : transaction (path) {
        transaction.replace_extension (".transaction");
        watch (path.parent_path ());
        share (path.replace_extension (".lock"),selection);
        verify ();
    }

    void verify () const {
        struct stat now {};
        if (inspect (transaction,now))
            throw WindowsCatalogConflict {"unfinished transaction, reopen the Windows VST helper"};
        // A first publisher creates the persistent lock before writing. If
        // the catalog had no lock, its continued absence is part of the read.
        for (auto const& name:names) {
            if (inspect (name.path,now)!=name.present)
                throw WindowsCatalogConflict {"catalog changed"};
            if (!name.present) continue;
            auto const& old=name.initial;
            std::error_code ec;
            if (old.st_dev!=now.st_dev || old.st_ino!=now.st_ino ||
                fs::canonical (name.path,ec)!=name.path || ec ||
                (!S_ISDIR (old.st_mode) && (old.st_size!=now.st_size ||
                old.st_ctim.tv_sec!=now.st_ctim.tv_sec || old.st_ctim.tv_nsec!=now.st_ctim.tv_nsec)))
                throw WindowsCatalogConflict {"catalog changed"};
        }
    }

    void unlock () const {
        legacy.unlock ();
        selection.unlock ();
    }

    // The generation check under the same leases is the snapshot boundary.
    // Adapters belong to an immutable rev-* and may take time to register.
    void finish () const {
        selection.lock ();
        legacy.lock ();
        verify ();
        unlock ();
    }
};

// A portable Wine is authorized only by a local selection. Both the
// profile and its executable files must still match that selection. Never
// obtain an executable or a search directory from a session or command.
static fs::path pinned_wine_file (WindowsCatalogRead& reading, Json const& pin, bool executable) {
    auto text=pin.at ("path").get<std::string> ();
    require (!text.empty () && text.front ()=='/' && text.find (':')==std::string::npos &&
        text.find ('\0')==std::string::npos && fs::canonical (text)==fs::path (text),"wine_path");
    struct stat s {};
    require (reading.watch (text,&s) && S_ISREG (s.st_mode) &&
        (s.st_uid==getuid () || !s.st_uid) &&
        !(s.st_mode & 06022) && s.st_size>0 && s.st_size<=134217728 &&
        (!executable || !access (text.c_str (),X_OK)),"wine_file");
    std::ifstream input (text,std::ios::binary);
    std::unique_ptr<GChecksum,decltype (&g_checksum_free)> sum (g_checksum_new (G_CHECKSUM_SHA256),g_checksum_free);
    unsigned char buf[16384];
    for (auto left=s.st_size;left>0;) {
        auto bytes=std::min<off_t> (left,sizeof buf);
        require (bool (input.read (reinterpret_cast<char*> (buf),bytes)),"wine_file");
        g_checksum_update (sum.get (),buf,bytes);
        left-=bytes;
    }
    require (input.peek ()==EOF && pin.at ("sha256")==g_checksum_get_string (sum.get ()),"wine_changed");
    return text;
}

static std::string check_wine_bundle (WindowsCatalogRead& reading, Json const& info,
                                      fs::path const& prefix, fs::path& wine) {
    auto const& runtime=info.at ("runtime");
    auto const& env=info.at ("environment");
    wine=pinned_wine_file (reading,runtime.at ("loader"),true);
    auto server=pinned_wine_file (reading,runtime.at ("server"),true);
    auto ntdll=pinned_wine_file (reading,runtime.at ("ntdll"),false);
    auto bin=wine.parent_path (), root=bin.parent_path ();
    auto lib=ntdll.parent_path ();
    if (lib.filename ()=="x86_64-unix") lib=lib.parent_path ();
    auto valid=[&] (fs::path const& dir) { return dir==root/"lib64/wine" || dir==root/"lib/wine"; };
    require (bin.filename ()=="bin" && (wine.filename ()=="wine" || wine.filename ()=="wine64") &&
        server.parent_path ()==bin && (server.filename ()=="wineserver" || server.filename ()=="wineserver64") &&
        (ntdll.filename ()=="ntdll.so" || ntdll.filename ()=="ntdll.dll.so") && valid (lib) &&
        (root.string ()+"/").find (prefix.string ()+"/")!=0 &&
        (prefix.string ()+"/").find (root.string ()+"/")!=0 &&
        info.at ("wine")==wine.string () && env.at ("WINELOADER")==wine.string () &&
        env.at ("WINESERVER")==server.string (),"wine_bundle");
    std::string dirs;
    if (runtime.at ("kind")=="proton") {
        require (prefix.filename ()=="pfx" && (root.filename ()=="files" || root.filename ()=="dist") &&
            pinned_wine_file (reading,runtime.at ("script"),true)==root.parent_path ()/"proton" &&
            pinned_wine_file (reading,runtime.at ("version"),false)==prefix.parent_path ()/"version" &&
            fs::canonical (prefix/"dosdevices/c:")==prefix/"drive_c","proton_bundle");
        auto const& list=runtime.at ("dll_dirs");
        require (list.is_array () && list.size ()>0 && list.size ()<=2,"proton_bundle");
        for (auto const& entry:list) {
            auto dir=entry.get<std::string> ();
            require (valid (dir) && fs::canonical (dir)==fs::path (dir),"proton_bundle");
            if (!dirs.empty ()) dirs+=":";
            dirs+=dir;
        }
        require (env.at ("WINEDLLPATH")==dirs,"proton_bundle");
    } else require (runtime.at ("kind")=="wine" && !env.contains ("WINEDLLPATH"),"wine_bundle");
    return dirs;
}
static fs::path session_bridge (fs::path host, fs::path const& module, fs::path const& target,
                                bool v3, PluginInfoPtr const& info, Json const& cfg) {
    auto entry=host/(v3 ? "dawlab-host-vst3.so":"dawlab-host-vst2.so");
    require (fs::is_regular_file (entry),"missing_adapter");
    auto mode=cfg.value ("group",0u);
    if (cfg.contains ("exceptions") && cfg["exceptions"].is_object ())
        mode=cfg["exceptions"].value (info->unique_id,mode);
    auto root=fs::path (getenv ("HOME"))/"bridge"/wine_hash (module.string ()+std::to_string (mode));
    auto relative=v3 ? module.lexically_relative (module.parent_path ().parent_path ().parent_path ().parent_path ()) : module.filename ();
    auto local=root/relative;
    if (!fs::exists (local)) {
        auto peer=v3 ? local.parent_path ().parent_path ()/"x86_64-win"/(module.stem ().string ()+".vst3")
                     : fs::path (local).replace_extension (".dll");
        fs::create_directories (local.parent_path ());
        fs::create_directories (peer.parent_path ());
        fs::create_symlink (target,peer);
        std::ofstream out (root/"dawlab.toml");
        out<<"[\"*\"]\n";
        if (mode==2 || (mode==1 && !info->creator.empty ())) {
            auto vendor=mode==2 ? std::string ("all") : info->creator;
            out<<"group = \"dawlab-"<<getpid ()<<"-"<<wine_hash (vendor).substr (0,12)<<"\"\n";
        }
        out.close ();
        require (out.good (),"bridge_config");
        fs::copy_file (entry,local);
    }
    return local;
}
static bool windows_class (std::string const& id, std::string const& type) {
    auto it=windows_classes.find (id);
    return it!=windows_classes.end () && type==(it->second.v3 ? "vst3":"lxvst");
}
static bool load_windows_catalog () {
#if defined(VST3_SUPPORT) && defined(LXVST_SUPPORT)
    if (wine_data.empty ()) return false;
    try {
        auto host=fs::canonical ("/proc/self/exe").parent_path ();
        auto box=host.parent_path ().parent_path ()/"DAW-Lab-Linux-67";
        auto directory=wine_data/"dawlab9/windows";
        auto selection=directory/("gpui-"+wine_hash (box.string ())+".json");
        WindowsCatalogRead reading (selection);
        auto prefix=directory/"default/pfx";
        Json config=Json::object ();
        if (reading.watch (selection)) {
            config=Json::parse (private_data (selection,1048576));
            require (config.is_object () && config.at ("prefix").is_string () &&
                (!config.contains ("keys") || config.at ("keys").is_object ()) &&
                (!config.contains ("runtimes") || (config.contains ("keys") && config.at ("runtimes").is_object ())),"invalid_index");
        }
        if (!pinned_wine_prefix.empty ()) {
            prefix=pinned_wine_prefix;
        } else if (!config.empty ()) {
            prefix=config.at ("prefix").get<std::string> ();
        }
        require (prefix.is_absolute () && prefix.string ().find ('\0')==std::string::npos);
        if (windows_used && prefix!=wine_prefix) return false;
        auto wine=box/"runtime/wine/bin/wine";
        auto bridge=host;
        auto key=[&] { return wine_hash (box.string ()+'\0'+prefix.string ()+'\0'+wine.string ()); };
        auto hash=key ();
        bool custom=config.contains ("runtimes") && config["runtimes"].contains (prefix.string ());
        if (custom) {
            hash=config["runtimes"].at (prefix.string ()).at ("key").get<std::string> ();
            require (prefix!=directory/"default/pfx" && hash.size ()==64 &&
                hash.find_first_not_of ("0123456789abcdef")==std::string::npos,"wine_runtime");
        }
        auto base=directory/"scan"/hash;
        reading.watch (base.parent_path ());
        reading.watch (base);
        if (!reading.watch (base/"gpui.json")) {
            reading.verify ();
            return false;
        }
        require (reading.watch (prefix) && reading.watch (prefix/"drive_c") &&
                 fs::canonical (prefix)==prefix && fs::is_regular_file (prefix/"system.reg") &&
                 fs::canonical (prefix/"drive_c")==prefix/"drive_c");
        auto index=Json::parse (private_data (base/"gpui.json",4194304));
        bool own=index.value ("provider","")=="dawlab-1";
        // A modern publisher always records a choice, including the default.
        // Old snapshots may instead rely on a separately verified current.json.
        if (own && reading.has_selection_lock () && !config.contains ("keys"))
            throw WindowsCatalogConflict {"incomplete selection"};
        auto const& keys=index.at ("keys");
        require (keys.is_object () && !keys.empty () && index.at ("modules").is_array () &&
                 !index.at ("modules").empty (),"invalid_index");
        // A pinned prefix may predate newer classes in the global key map.
        // Its own keys must still refer to the same classes.
        if (config.contains ("keys")) {
            for (auto it=keys.begin ();it!=keys.end ();++it)
                require (config.at ("keys").at (it.key ())==it.value (),"invalid_index");
        }
        auto rev=index.at ("profile").get<std::string> ();
        require (rev.size ()==36 && rev.substr (0,4)=="rev-" && rev.find_first_not_of ("0123456789abcdef",4)==std::string::npos);
        auto profile=base/rev;
        require (reading.watch (profile) && reading.watch (profile/"profile.json"),"invalid_index");
        auto raw=private_data (profile/"profile.json",16777216);
        auto digest=wine_hash (raw);
        require (index.at ("sha256")==digest);
        if (!own) {
            // Previous profiles remain readable, but their adapters are never
            // instantiated. Session paths always point to our own entry point.
            reading.share (base,reading.legacy,true);
            require (reading.watch (base/"current.json"),"invalid_index");
            auto pointer=Json::parse (private_data (base/"current.json",65536));
            require (pointer.at ("sha256")==digest && pointer.at ("profile")==profile.string ());
        }
        // A portable bundle can require hashing multiple executables. Let
        // publishers proceed while validating it, then recheck the sources.
        reading.unlock ();
        auto info=Json::parse (raw);
        auto const& env=info.at ("environment");
        require (info.at ("root")==box.string () && env.at ("WINEPREFIX")==prefix.string ());
        std::string dll_path;
        if (custom) {
            require (own && info.at ("provider")=="dawlab-1" && info.at ("prefix")==prefix.string () &&
                config["runtimes"].at (prefix.string ()).at ("sha256")==digest,"wine_runtime");
            dll_path=check_wine_bundle (reading,info,prefix,wine);
            require (hash==key (),"wine_runtime");
        } else {
            require (!info.contains ("runtime") && env.at ("WINELOADER")==fs::canonical (wine).string () &&
                env.at ("WINESERVER")==fs::canonical (wine.parent_path ()/"wineserver").string ());
        }
        // Check even the cache hit, before touching any process-global state.
        reading.finish ();
        if (wine_generation==digest) return !windows_classes.empty ();
        auto identity=custom ? wine_hash (info.at ("runtime").dump ()) : std::string ();
        if (windows_used && identity!=wine_runtime_identity) return false;
        auto& pm=PluginManager::instance ();
        // Metadata can be replaced while no Windows code has run in this
        // worker. The same UID may exist in both prefixes.
        auto settings=bridge_settings ();
        if (!windows_used) {
            if (!windows_modules.empty ()) pm.forget_studio_wrappers (windows_modules);
            windows_classes.clear ();
            windows_modules.clear ();
            wine_generation.clear ();
            wine_runtime_identity=identity;
            wine_prefix=prefix;
            unsetenv ("WINEDLLOVERRIDES");
            unsetenv ("WINEDLLPATH");
            if (!dll_path.empty ()) setenv ("WINEDLLPATH",dll_path.c_str (),1);
            for (auto k:{"WINEPREFIX","WINELOADER","WINESERVER","WINEDLLOVERRIDES"})
                if (env.contains (k)) setenv (k,env.at (k).get<std::string> ().c_str (),1);
            setenv ("WINEDEBUG","-all",1);
            setenv ("DAWLAB_HOST_DIR",bridge.c_str (),1);
            if (windows_live) setenv ("DAWLAB_HOST_LIVE","1",1);
            setenv ("DAWLAB_WINE_RT",windows_live && settings.value ("realtime",true) ? "1":"0",1);
            setenv ("PATH",(bridge.string ()+":"+wine.parent_path ().string ()+":/usr/bin:/bin").c_str (),1);
            setenv ("LC_ALL","C.UTF-8",1);
        }
        for (auto const& entry:index.at ("modules")) {
            try {
                bool v3=entry.at ("v3").get<bool> ();
                auto dir=profile/(v3?"home/.vst3/yabridge":"home/.vst/yabridge");
                auto module=dir/entry.at ("module").get<std::string> ();
                require (module.extension ()==".so" && fs::canonical (module)==module &&
                         module.string ().find (dir.string ()+"/")==0);
                auto peer=v3 ? module.parent_path ().parent_path ()/"x86_64-win"/(module.stem ().string ()+".vst3")
                             : fs::path (module).replace_extension (".dll");
                auto target=fs::canonical (peer).string ();
                require (target.find (prefix.string ()+"/drive_c/")==0 &&
                         std::find (info.at ("targets").begin (),info.at ("targets").end (),target)!=info.at ("targets").end ());
                auto image=private_data (module,4194304);
                if (own) {
                    auto adapter=host/(v3?"dawlab-host-vst3.so":"dawlab-host-vst2.so");
                    std::ifstream stream (adapter);
                    std::string loader (image.size (), '\0');
                    require (fs::file_size (adapter)==image.size () &&
                             stream.read (loader.data (),loader.size ()) && loader==image);
                } else {
                    // Linux kit 67. Pin the old cache ABI without loading a
                    // library from the private scan directory or Studio kit.
                    require (wine_hash (image)==(v3?
                        "6b13dd26a55fd3855dbcb3cad7168f7cdcaa7dceafa50f6096f35b58dfa89eca":
                        "b4533abe7eb6a1699fec7d3bb8343c8a7c72f6da23f6305b03fde33dbe7e41bf"));
                }
                auto bundle=v3 ? module.parent_path ().parent_path ().parent_path () : module;
                auto cache=fs::path (v3 ? vst3_cache_file (module.string ()) : vst2_cache_file (module.string ()));
                require (cache.filename ().string ()==entry.at ("cache"));
                auto bytes=private_data (profile/"gpui"/cache.filename (),4194304);
                if (windows_modules.count (module.string ())) continue;
                fs::create_directories (cache.parent_path ());
                { std::ofstream out (cache); out<<bytes; require (out.good ()); }
                if (!pm.add_studio_wrapper (bundle.string (),v3)) continue;
                windows_modules.insert (module.string ());
                for (auto const& p : v3 ? pm.vst3_plugin_info () : pm.lxvst_plugin_info ()) {
                    if (p->path!=module.string () || studio_vst (p->unique_id) || windows_classes.count (p->unique_id)) continue;
                    auto key=index.at ("keys").at (p->unique_id).get<unsigned> ();
                    require (key>=102 && key<=1023);
                    // Never let an indexed wrapper shadow a native class.
                    auto const& plugins=v3 ? pm.vst3_plugin_info () : pm.lxvst_plugin_info ();
                    auto it=std::find_if (plugins.begin (),plugins.end (),[&](auto const& t){return t->unique_id==p->unique_id;});
                    if (it!=plugins.end () && *it==p) {
                        auto adapter=session_bridge (host,module,target,v3,p,settings);
                        p->path=adapter.string ();
                        windows_modules.insert (p->path);
                        windows_classes.emplace (p->unique_id,WindowsClass {v3,key,p});
                    }
                }
            } catch (...) { std::cerr<<"DAW Lab: skipped invalid Windows VST entry\n"; }
        }
        if (!windows_classes.empty ()) wine_generation=digest;
        return !windows_classes.empty ();
    } catch (WindowsCatalogConflict const& e) {
        std::cerr<<"DAW Lab: Windows VST "<<e.message<<". Retry refresh.\n";
    } catch (...) { std::cerr<<"DAW Lab: Windows VST index unavailable. Activate the profile again.\n"; }
#endif
    return false;
}
