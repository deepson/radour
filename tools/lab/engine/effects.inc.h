// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-02/04. One source of truth for the insert picker, clone and
// session validation. File paths and untrusted plugin URIs are never
// accepted from a session or control client.
using EffectNames = std::vector<std::pair<std::string,std::string>>;
static EffectNames const& admitted_effects () {
    static const EffectNames effects = []{
        EffectNames list {
            {"urn:ardour:a-eq","ACE EQ"}, {"urn:ardour:a-comp","ACE Compressor"},
            {"urn:ardour:a-comp#stereo","ACE Compressor · Stereo"},
            {"urn:ardour:a-delay","ACE Delay"}, {"urn:ardour:a-reverb","ACE Reverb"},
            {"urn:ardour:a-exp","ACE Expander"},{"urn:ardour:a-exp#stereo","ACE Expander · Stereo"}
        };
        for (auto const& p : EffectNames {
             {"para_equalizer_x8","Parametric EQ ×8"}, {"compressor","Compressor"},
             {"deesser","De-esser"}, {"expander","Expander"}, {"gate","Gate"},
             {"limiter","Limiter"}, {"comp_delay","Compensation Delay"}}) {
            for (auto suffix : {std::string ("mono"),std::string ("stereo")}) {
                list.emplace_back ("http://lsp-plug.in/plugins/lv2/"+p.first+"_"+suffix,
                    "LSP "+p.second+" · "+suffix);
            }
        }
        for (auto name : {"Deesser","Compressor","Saturator","TapeSimulator","Exciter","Reverb","VintageDelay","Limiter"})
            list.emplace_back (std::string ("http://calf.sourceforge.net/plugins/")+name, std::string ("Calf ")+name);
        for (auto bands : {4,10}) for (bool stereo : {false,true}) {
            list.emplace_back ("http://eq10q.sourceforge.net/eq/eq"+std::to_string (bands)+(stereo?"qs":"qm"),
                "EQ10Q ×"+std::to_string (bands)+(stereo?" · stereo":" · mono"));
        }
        // Keep 0..32 stable. Profiles use these keys as bits in the favorite
        // and editor masks. SC variants have additional LV2 sideChainOf ports.
        for (auto const& p : EffectNames {
             {"sc_compressor","Sidechain Compressor"}, {"sc_gate","Sidechain Gate"},
             {"sc_expander","Sidechain Expander"}, {"sc_deesser","Sidechain De-esser"},
             {"sc_limiter","Sidechain Limiter"}, {"sc_autogain","Sidechain Auto Gain"},
             {"autogain","Auto Gain"}, {"clipper","Clipper"}, {"filter","Filter"},
             {"para_equalizer_x16","Parametric EQ ×16"}, {"graph_equalizer_x16","Graphic EQ ×16"},
             {"slap_delay","Slap Delay"}, {"chorus","Chorus"}, {"mb_compressor","Multiband Compressor"}}) {
            for (auto suffix : {std::string ("mono"),std::string ("stereo")}) {
                list.emplace_back ("http://lsp-plug.in/plugins/lv2/"+p.first+"_"+suffix,
                    "LSP "+p.second+" · "+suffix);
            }
        }
        for (int channels : {1,2}) {
            list.emplace_back ("http://lsp-plug.in/plugins/lv2/spectrum_analyzer_x"+std::to_string (channels),
                "LSP Spectrum Analyzer ×"+std::to_string (channels));
        }
        return list;
    } ();
    return effects;
}

static bool admitted_insert (std::string const& id) {
    auto const& effects = admitted_effects ();
    return std::any_of (effects.begin (),effects.end (),[&] (auto const& e) {return e.first == id;});
}

// Link only the three known DSP bundles in the adjacent installed box
// into the throwaway profile. No global or user LV2 paths, no duplicate
// ACEs. The independent verification process gets exactly the same bank.
static void include_box_effects (fs::path const& host, fs::path const& temp, std::string& paths) {
    // Include the LV2 class vocabulary, never the system plug-in path.
    // Without it Lilv labels everything as the root class "Plugin".
    paths += ":" + temp.string ();
    std::error_code ec;
    for (auto root : {"/usr/lib/lv2","/usr/lib64/lv2","/usr/share/lv2"}) {
        auto core=fs::path (root)/"core.lv2";
        if (!fs::is_regular_file (core/"lv2core.ttl",ec) || !fs::is_regular_file (core/"manifest.ttl",ec)) continue;
        fs::create_directory_symlink (core,temp/"core.lv2",ec);
        if (!ec) break;
    }
    auto kit = dawlab_kit (host);
    if (kit.empty ()) return;
    auto bank = kit / "lib/ardour9/LV2";
    if (fs::canonical (bank,ec) != bank || ec) return;
    for (auto name : {"lsp-plugins.lv2","calf.lv2","sapistaEQv2.lv2"}) {
        auto src = bank / name;
        if (!fs::is_directory (src,ec) || fs::is_symlink (src,ec) || !fs::is_regular_file (src / "manifest.ttl",ec)) continue;
        fs::create_directory_symlink (src,temp / name,ec);
    }
}

// HOST-06. The index is produced by a separate scanner. Files or class
// paths supplied by a session or control client never participate in lookup.
static constexpr char const* voice_uid = "ABCDEF019182FAEB5765726D526E6E31";
static constexpr char const* voice_module = "/usr/lib/vst3/rnnoise.vst3/Contents/x86_64-linux/rnnoise.so";
static constexpr char const* lsp_module = "/usr/lib/vst3/lsp-plugins.vst3/Contents/x86_64-linux/lsp-plugins.so";
// HOST-06. Immutable keys are shared by existing profiles, favorites
// and per-class editor policy, independently of the scanner's order.
struct StudioVst {
    unsigned key;
    char const* id;
    char const* name;
    unsigned channels;
    bool lsp;
    char const* vendor () const { return lsp ? "LSP VST3" : "werman"; }
    char const* module () const { return lsp ? lsp_module : voice_module; }
};

static std::vector<StudioVst> const& studio_vsts () {
    static std::vector<StudioVst> const classes = {
        {63, voice_uid, "RNNoise suppression for voice", 1, false},
        {64, "647370206B316D202020202062677379", "LSP Compressor Mono", 1, true},
        {65, "647370206B31732020202020756E7363", "LSP Compressor Stereo", 2, true},
        {66, "647370206473316D202020206473316D", "LSP Deesser Mono", 1, true},
        {67, "64737020647331732020202064733173", "LSP Deesser Stereo", 2, true},
        {68, "6473702067316D202020202075723065", "LSP Gate Mono", 1, true},
        {69, "6473702067317320202020207767346F", "LSP Gate Stereo", 2, true},
        {70, "6473702062316D20202020206A7A357A", "LSP Limiter Mono", 1, true},
        {71, "64737020623173202020202072667563", "LSP Limiter Stereo", 2, true},
        {72, "647370207065386D2020202064683338", "LSP Parametric Equalizer x8 Mono", 1, true},
        {73, "64737020706538732020202061356538", "LSP Parametric Equalizer x8 Stereo", 2, true},
        {74, "64737020666C746D20202020666C746D", "LSP Filter Mono", 1, true},
        {75, "64737020666C747320202020666C7473", "LSP Filter Stereo", 2, true},
        {76, "6473702065316D202020202074646471", "LSP Expander Mono", 1, true},
        {77, "64737020653173202020202061753066", "LSP Expander Stereo", 2, true},
        {78, "647370206470316D202020206C71706D", "LSP Dynamics Processor Mono", 1, true},
        {79, "64737020647031732020202061617439", "LSP Dynamics Processor Stereo", 2, true},
        {80, "647370206167316D202020206167316D", "LSP Autogain Mono", 1, true},
        {81, "64737020616731732020202061673173", "LSP Autogain Stereo", 2, true},
        {82, "64737020636C316D20202020636C316D", "LSP Clipper Mono", 1, true},
        {83, "64737020636C317320202020636C3173", "LSP Clipper Stereo", 2, true},
        {84, "647370206368316D202020206368316D", "LSP Chorus Mono", 1, true},
        {85, "64737020636831732020202063683173", "LSP Chorus Stereo", 2, true},
        {86, "6473702066316D20202020206C66316D", "LSP Flanger Mono", 1, true},
        {87, "6473702066317320202020206C663173", "LSP Flanger Stereo", 2, true},
        {88, "647370207068316D202020207068316D", "LSP Phaser Mono", 1, true},
        {89, "64737020706831732020202070683173", "LSP Phaser Stereo", 2, true},
        {90, "647370207661316D202020206A617638", "LSP Delay Compensator Mono", 1, true},
        {91, "64737020766131732020202071707772", "LSP Delay Compensator Stereo", 2, true},
        {92, "647370207366316D2020202066656C69", "LSP Surge Filter Mono", 1, true},
        {93, "64737020736631732020202063726A66", "LSP Surge Filter Stereo", 2, true},
        {94, "647370206C6B316D20202020656E6F39", "LSP Loudness Compensator Mono", 1, true},
        {95, "647370206C6B31732020202077766130", "LSP Loudness Compensator Stereo", 2, true},
        {96, "647370206262316D202020206262316D", "LSP Beat Breather Mono", 1, true},
        {97, "64737020626231732020202062623173", "LSP Beat Breather Stereo", 2, true},
        {98, "647370206763316D202020206E67636D", "LSP GOTT Compressor Mono", 1, true},
        {99, "6473702067633173202020206E676373", "LSP GOTT Compressor Stereo", 2, true},
        {100, "647370206D62636C316D2020434C314D", "LSP Multiband Clipper Mono", 1, true},
        {101, "647370206D62636C31732020434C3153", "LSP Multiband Clipper Stereo", 2, true},
    };
    return classes;
}

static StudioVst const* studio_vst (std::string const& id) {
    if (id.size ()==32)
        for (auto const& c:studio_vsts ()) if (id==c.id) return &c;
    return nullptr;
}

static bool indexed_vst (StudioVst const& c) {
#ifdef VST3_SUPPORT
    for (auto const& p:PluginManager::instance ().vst3_plugin_info ()) {
        if (p->unique_id==c.id && p->creator==c.vendor () && p->path==c.module () &&
            p->n_inputs.n_audio ()==c.channels && p->n_outputs.n_audio ()==c.channels) return true;
    }
#endif
    return false;
}

static void include_vst3_index (fs::path const& host) {
#ifdef VST3_SUPPORT
    for (auto module : {voice_module,lsp_module}) {
        auto const source=host/"vst3"/(fs::path (module).stem ().string ()+".v3i");
        std::error_code ec;
        if (!fs::is_regular_file (source,ec) || fs::canonical (source,ec)!=source ||
            fs::file_size (source,ec)>1048576 || !fs::is_regular_file (module,ec) ||
            fs::canonical (module,ec)!=module) continue;
        auto cache=fs::path (vst3_cache_file (module));
        fs::create_directories (cache.parent_path (),ec);
        fs::copy_file (source,cache,fs::copy_options::none,ec);
    }
#endif
}
#include "windows_catalog.inc.h"
static bool admitted_strip (std::string const& id) {
    auto spec=studio_vst (id);
    return spec ? indexed_vst (*spec) : windows_classes.count (id) || admitted_insert (id);
}
static PluginPtr new_effect (Session& session,std::string const& id) {
    require (admitted_strip (id),"unsupported_plugin");
    auto it=windows_classes.find (id);
    if (it!=windows_classes.end ()) windows_used=true;
    auto plug=it==windows_classes.end () ? find_plugin (session,id,studio_vst (id) ? VST3 : LV2) : it->second.info->load (session);
    require (plug && plug->unique_id ()==id,"missing_plugin");
    return plug;
}

static Json effect_catalog () {
    // All scans finish before creating the first Surface. This cache is
    // process-local (one engine and one session per process).
    static const Json catalog = [] {
        Json available = Json::array ();
        auto const& plugins = PluginManager::instance ().lv2_plugin_info ();
        // Stable favorite index. Append new entries only, never reuse keys.
        unsigned key = 0;
        for (auto const& pair : admitted_effects ()) {
            auto slot = key++;
            auto it = std::find_if (plugins.begin (),plugins.end (),[&](auto const& p) {
                return p->unique_id == pair.first;
            });
            if (it != plugins.end ()) available.push_back ({{"key",slot},{"uri",pair.first},{"name",pair.second},
                {"maker",(*it)->creator},{"category",(*it)->category},{"inputs",(*it)->n_inputs.n_audio ()},
                {"outputs",(*it)->n_outputs.n_audio ()}});
        }
        for (auto const& c:studio_vsts ()) {
            if (!indexed_vst (c)) continue;
            std::string name=c.name;
            auto group=c.lsp ? name.substr (4,name.rfind (' ')-4) : std::string ("Noise suppression");
            if (c.lsp) name+=" · VST3";
            available.push_back ({{"key",c.key},{"uri",c.id},
                {"name",name},{"maker",c.vendor ()},{"format","VST3"},
                {"category",group},{"inputs",c.channels},{"outputs",c.channels}});
        }
        return available;
    } ();
    Json combined=catalog;
    for (auto const& entry:windows_classes) {
        auto const& c=entry.second;
        auto const& p=c.info;
        std::string format=c.v3 ? "Windows VST3" : "Windows VST2";
        combined.push_back ({{"key",c.key},{"uri",entry.first},{"name",p->name+" · "+format},
            {"maker",p->creator},{"format",format},{"category",p->category},
            {"inputs",p->n_inputs.n_audio ()},{"outputs",p->n_outputs.n_audio ()}});
    }
    return combined;
}
