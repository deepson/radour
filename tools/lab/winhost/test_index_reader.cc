// SPDX-License-Identifier: GPL-3.0-or-later
// Small Linux host for the real load_windows_catalog(). The fake plugin manager
// only records metadata. Nothing in the synthetic prefix is loaded or executed.
#include <algorithm>
#include <cerrno>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <map>
#include <memory>
#include <set>
#include <string_view>
#include <vector>
#include <fcntl.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>
#include <glib.h>
#include <nlohmann/json.hpp>

namespace fs = std::filesystem;
using Json = nlohmann::json;

static std::string barrier;
static void pause_at (std::string_view point) {
    if (point!=barrier) return;
    barrier.clear ();
    std::cout<<"reading"<<std::endl;
    std::string line;
    if (!std::getline (std::cin,line) || line!="resume") std::abort ();
}

static void require (bool ok, const char* code = "invalid") {
    if (!ok) throw std::runtime_error (code);
    // Interleave after lstat in private_data or pinned_wine_file, without
    // timing loops, production test hooks or changing the verifier.
    pause_at (code);
}

struct PluginInfo {
    std::string path, unique_id="synth", creator="synthetic";
};
using PluginInfoPtr = std::shared_ptr<PluginInfo>;

struct PluginManager {
    std::vector<PluginInfoPtr> entries;
    unsigned changes=0;
    static PluginManager& instance () {
        static PluginManager manager;
        return manager;
    }
    void forget_studio_wrappers (std::set<std::string> const&) {
        ++changes;
        entries.clear ();
    }
    bool add_studio_wrapper (std::string const& name, bool) {
        pause_at ("register");
        ++changes;
        entries.push_back (std::make_shared<PluginInfo> (PluginInfo{name}));
        return true;
    }
    auto const& vst3_plugin_info () const { return entries; }
    auto const& lxvst_plugin_info () const { return entries; }
};

static bool studio_vst (std::string const&) { return false; }
static std::string vst2_cache_file (std::string const&) { return std::string (getenv ("HOME"))+"/cache/A.v2i"; }
static std::string vst3_cache_file (std::string const&) { return std::string (getenv ("HOME"))+"/cache/A.v3i"; }

#define VST3_SUPPORT 1
#define LXVST_SUPPORT 1
#include "../engine/windows_catalog.inc.h"

static Json state () {
    Json result={{"prefix",wine_prefix.string ()},{"generation",wine_generation},
        {"runtime",wine_runtime_identity},{"used",windows_used},{"modules",windows_modules},
        {"changes",PluginManager::instance ().changes},{"classes",Json::object ()}};
    for (auto const& entry:windows_classes)
        result["classes"][entry.first]={entry.second.key,entry.second.info->path};
    for (auto key:{"WINEPREFIX","WINELOADER","WINESERVER","WINEDLLOVERRIDES","WINEDLLPATH","PATH"})
        if (auto value=getenv (key)) result[key]=value;
    return result;
}

int main () {
    std::string line;
    if (!std::getline (std::cin,line)) return 2;
    auto request=Json::parse (line);
    wine_data=request.at ("data").get<std::string> ();
    pinned_wine_prefix=request.value ("pinned","");
    if (request.contains ("previous")) {
        wine_prefix=request.at ("previous").get<std::string> ();
        wine_generation=request.value ("generation","previous");
        windows_used=request.value ("used",true);
        windows_modules.insert ("keep");
        windows_classes.emplace ("keep",WindowsClass{false,103,std::make_shared<PluginInfo> ()});
    }
    auto before=state ();
    barrier=request.value ("pause","");
    auto loaded=load_windows_catalog ();
    auto after=state ();
    std::cout<<Json{{"loaded",loaded},{"unchanged",before==after},{"state",after}}.dump ()<<std::endl;
}
