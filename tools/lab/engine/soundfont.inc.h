// SPDX-License-Identifier: GPL-3.0-or-later
// INST-03. No external files or application-wide paths in the protocol.
static constexpr char const* fluid_uri = "urn:ardour:a-fluidsynth";
static constexpr char const* fluid_bank = "urn:ardour:a-fluidsynth:sf2file";
static constexpr char const* fluid_name = "RadourSoundFont";

static bool has_fluid () {
    return fs::is_regular_file (engine_resources ()/"build/libs/LV2/a-fluidsynth.lv2/manifest.ttl");
}

static bool sf2_name (std::string const& name) {
    return name.size () > 4 && name.size () <= 200 && name[0] != '.' &&
           name.find_first_of (":/\\") == std::string::npos &&
           !g_ascii_strcasecmp (name.c_str ()+name.size ()-4, ".sf2") &&
           g_utf8_validate (name.c_str (), name.size (), nullptr) &&
           std::none_of (name.begin (),name.end (),[] (unsigned char c) { return c < 32 || c == 127; });
}

static bool sf2_header (fs::path const& path) {
    struct stat st;
    if (::lstat (path.c_str (), &st) || !S_ISREG (st.st_mode) || st.st_nlink != 1 ||
        st.st_size < 128 || st.st_size > 512LL*1024*1024) return false;
    char data[12];
    if (!std::ifstream (path, std::ios::binary).read (data, sizeof data)) return false;
    uint32_t size;
    std::memcpy (&size, data+4, 4);
    return !std::memcmp (data, "RIFF", 4) && !std::memcmp (data+8, "sfbk", 4) && GUINT32_FROM_LE (size) == st.st_size-8;
}

static std::vector<std::string> soundfonts (fs::path const& project) {
    std::vector<std::string> files;
    auto dir = project / "Import";
    std::error_code ec;
    if (!has_fluid () || !fs::is_directory (fs::symlink_status (dir, ec))) return files;
    for (fs::directory_iterator i (dir, ec), end; !ec && i != end && files.size () < 64; i.increment (ec)) {
        auto filename = i->path ().filename ().string ();
        if (sf2_name (filename) && fs::is_regular_file (i->symlink_status (ec))) files.push_back (filename);
    }
    std::sort (files.begin (), files.end ());
    return files;
}

static bool is_fluid (std::shared_ptr<PluginInsert> const& fx) {
    return fx && fx->plugin () && fx->plugin ()->unique_id () == fluid_uri;
}

static std::string bank_label (std::shared_ptr<PluginInsert> const& fx) {
    if (!is_fluid (fx)) return {};
    auto node = fx->extra_xml (fluid_name);
    auto name = node ? attr (*node,"name") : "";
    return sf2_name (name) ? name : "";
}

// Lilv stores external media as symlinks. Start with the bank inside the
// *new* insert's state directory so state.ttl contains a simple relative
// URI. Never relax the no-links rule on imported or restored sessions.
struct StagedBank {
    fs::path file;
    ~StagedBank () {
        if (file.empty ()) return;
        // Only our newly created, uncommitted file. Never descend into
        // other plugin data or remove an existing bank.
        std::error_code ec;
        fs::remove (file, ec);
        fs::remove (file.parent_path (), ec);
    }
};
static void stage_sf2 (StagedBank& staged, fs::path const& project, std::string const& id, std::string const& name) {
    require (sf2_name (name), "invalid_soundfont");
    auto src = project / "Import" / name;
    auto dest = project / "plugins" / id / "state1" / "Bank.sf2";
    std::error_code ec;
    require (dest.string ().size () < 1024 && fs::canonical (src,ec)==src && sf2_header (src), "invalid_soundfont");
    require (fs::file_size (src) < fs::space (project).available, "storage");
    require (fs::weakly_canonical (dest.parent_path (),ec) == dest.parent_path () &&
             fs::create_directories (dest.parent_path (),ec), "soundfont_copy");
    staged.file = dest;
    require (fs::copy_file (src, dest, fs::copy_options::none, ec) && sf2_header (dest), "soundfont_copy");
}

static void check_sf2_state (XMLNode const& processor, fs::path const& project) {
    auto state = processor.child ("lv2");
    auto id = attr (processor, "id");
    require (state && attr (*state, "template-dir").empty () && attr (*state, "state-dir") == "state1" &&
             !id.empty () && id.find_first_not_of ("0123456789") == std::string::npos, "soundfont_state");
    auto dir = project / "plugins" / id / "state1";
    auto extra = processor.child ("Extra");
    auto label = extra ? extra->child (fluid_name) : nullptr;
    auto path = dir / "Bank.sf2";
    // Only a missing local file can be reassigned. Never load a damaged
    // file or fall back to another directory or an external bank.
    require (label && sf2_name (attr (*label, "name")) && path.string ().size () < 1024 &&
             (!fs::exists (path) || sf2_header (path)) && fs::is_regular_file (dir / "state.ttl") &&
             fs::file_size (dir / "state.ttl") < 16384, "soundfont_state");
    std::ifstream in (dir/"state.ttl");
    std::string text {std::istreambuf_iterator<char> (in), std::istreambuf_iterator<char> ()};
    std::string const ref = "<urn:ardour:a-fluidsynth:sf2file> <Bank.sf2>";
    auto index = text.find (ref);
    require (index != std::string::npos && text.find (fluid_bank) == index + 1 &&
             text.find (fluid_bank, index + ref.size ()) == std::string::npos &&
             text.find ("file:") == std::string::npos && text.find ("@base") == std::string::npos &&
             text.find ("BASE") == std::string::npos, "soundfont_state");
}

static fs::path sf2_path (Session& session, std::shared_ptr<PluginInsert> const& fx) {
    return fs::path (session.plugins_dir ()) / fx->id ().to_s () / "state1" / "Bank.sf2";
}

static bool missing_sf2 (Session& session, std::shared_ptr<PluginInsert> const& fx) {
    return is_fluid (fx) && !fs::is_regular_file (sf2_path (session, fx));
}

// A selected instrument is not ready until its LV2 worker confirms the
// actual bank through patch:Set. In particular a fast offline backend may
// otherwise race the first note against the asynchronous SoundFont load.
static void await_sf2 (Owner& owner, Session& session, std::shared_ptr<PluginInsert> const& fx, bool install) {
    auto p = fx->plugin ();
    auto key = URIMap::instance ().uri_to_id (fluid_bank);
    auto path = sf2_path (session, fx).string ();
    if (install) p->set_property (key,Variant (Variant::PATH, path));
    auto deadline = std::chrono::steady_clock::now () + 8s;
    do {
        owner.pump ();
        {
            PBD::Mutex::Lock lock (session.engine ().process_lock ());
            auto value = p->get_property_value (key);
            if (value.type () == Variant::PATH && value.get_path () == path) return;
        }
        std::this_thread::sleep_for (5ms);
    } while (std::chrono::steady_clock::now () < deadline);
    throw Rejected {"soundfont_load"};
}

static void check_banks (Session& session, Owner* opening = nullptr, bool recover = false) {
    auto routes = session.get_routes ();
    for (auto const& r : *routes) {
        auto fx = std::dynamic_pointer_cast<PluginInsert> (r->the_instrument ());
        if (!is_fluid (fx)) continue;
        if (recover && missing_sf2 (session, fx)) continue;
        require (sf2_header (sf2_path (session, fx)), "soundfont_missing");
        if (opening) await_sf2 (*opening, session, fx, false);
    }
}
