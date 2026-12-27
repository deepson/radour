// SPDX-License-Identifier: GPL-3.0-or-later
// ROLL-09. A visual keyboard map. No synth parameter, incoming MIDI
// filter or recorded event is changed. The twelve-tone key remains native.
static constexpr char const* tuning_node = "RadourTuning";
static bool tuning_name (std::string const& name, char const* ext) {
    return name.size () > 4 && name.size () <= 200 && name[0] != '.' &&
           name.find_first_of (":/\\") == std::string::npos &&
           !g_ascii_strcasecmp (name.c_str () + name.size () - 4, ext) &&
           g_utf8_validate (name.c_str (), name.size (), nullptr) &&
           std::none_of (name.begin (),name.end (),[] (unsigned char c) { return c < 32 || c == 127; });
}

std::vector<std::string> tuning_files () const {
    std::vector<std::string> files;
    auto dir = file.path ().parent_path () / "Import";
    std::error_code ec;
    if (!fs::is_directory (fs::symlink_status (dir, ec))) return files;
    for (fs::directory_iterator i (dir, ec), end; !ec && i != end && files.size () < 128; i.increment (ec)) {
        auto n = i->path ().filename ().string ();
        if ((tuning_name (n,".scl") || tuning_name (n,".kbm")) && fs::is_regular_file (i->symlink_status (ec))) files.push_back (n);
    }
    std::sort (files.begin (), files.end ());
    return files;
}

// Keep only numeric tokens. File descriptions and comments can use a
// legacy encoding. The saved project is independent of the import folder.
std::string tuning_data (std::string const& name, bool description) const {
    auto dir = file.path ().parent_path () / "Import";
    int parent = ::open (dir.c_str (), O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC);
    require (parent >= 0, "missing_tuning");
    int fd = ::openat (parent, name.c_str (), O_RDONLY|O_NONBLOCK|O_NOFOLLOW|O_CLOEXEC);
    ::close (parent);
    require (fd >= 0, "missing_tuning");
    struct stat s {};
    std::array<char,16385> buf;
    ssize_t n = -1;
    if (!::fstat (fd,&s) && S_ISREG (s.st_mode) && s.st_nlink == 1 && s.st_size > 0 && s.st_size < ssize_t (buf.size ()))
        n = ::read (fd, buf.data (), buf.size ());
    ::close (fd);
    require (n > 0 && n == s.st_size, "invalid_tuning");
    std::string text (buf.data (),n), clean;
    require (text.find ('\0') == std::string::npos, "invalid_tuning");
    if (text.compare (0,3,"\xef\xbb\xbf") == 0) text.erase (0,3);
    std::istringstream input (text);
    for (std::string line; std::getline (input,line);) {
        auto p = line.find_first_not_of (" \t\r");
        if (p != std::string::npos && line[p] == '!') continue;
        if (description) { description = false; continue; }
        if (p == std::string::npos) continue;
        auto token = line.substr (p,line.find_first_of (" \t\r!",p) - p);
        require (token.size () <= 32 && token.find_first_not_of ("0123456789.+-/xX") == std::string::npos, "invalid_tuning");
        if (!clean.empty ()) clean += ' ';
        clean += token;
    }
    require (!clean.empty (), "invalid_tuning");
    return clean;
}

struct Tuning {
    std::string scl, kbm, steps, map;
    std::string id () const {
        if (scl.empty ()) return "default";
        auto data = Json::array ({scl,kbm,steps,map}).dump ();
        auto digest = g_compute_checksum_for_string (G_CHECKSUM_SHA256, data.c_str (), data.size ());
        std::string result (digest);
        g_free (digest);
        return result;
    }
    // Scala integer intervals are ratios, decimal intervals are cents.
    static double decimal (std::string const& token) {
        char* end = nullptr;
        auto v = g_ascii_strtod (token.c_str (), &end);
        require (!token.empty () && token.size () <= 32 && end == token.data () + token.size () &&
                 token.find_first_not_of ("0123456789.+-") == std::string::npos && std::isfinite (v), "invalid_tuning");
        return v;
    }
    static int integer (std::string const& token, int lo, int hi) {
        auto v = decimal (token);
        require (token.find ('.') == std::string::npos && v >= lo && v <= hi, "invalid_tuning");
        return int (v);
    }
    static double interval (std::string const& token) {
        if (token.find ('.') != std::string::npos) return decimal (token)/1200.;
        auto slash = token.find ('/');
        auto a = integer (token.substr (0,slash),1,INT32_MAX);
        auto b = slash == std::string::npos ? 1 : integer (token.substr (slash+1),1,INT32_MAX);
        return std::log2 (double (a)/b);
    }
    // keys[pitch] = [mark, degree relative to the middle key, microhertz].
    Json keys (MusicalKey const* key) const {
        Json out = Json::array ();
        if (scl.empty ()) {
            int root = key ? int (key->root ()) % 12 : 0;
            int mask = key ? key->ring_id () & 4095 : 4095;
            for (int k = 0; k < 128; ++k) {
                int pc = (k + 12 - root) % 12;
                int mark = !pc ? 2 : (mask >> pc) & 1;
                out.push_back ({mark,k-60-root,std::llround (440e6 * std::exp2 ((k-69)/12.))});
            }
            return out;
        }
        std::istringstream s (steps), m (map);
        auto take = [] (std::istringstream& stream) {
            std::string t;
            require (bool (stream >> t), "invalid_tuning");
            return t;
        };
        int n = integer (take (s),1,128);
        std::vector<double> scale {0.};
        for (int i = 0; i < n; ++i) scale.push_back (interval (take (s)));
        std::string extra;
        require (!(s >> extra) && scale.back () > 0., "invalid_tuning");
        int size = 0, lo = 0, hi = 127, middle = 60, reference = 69, period = n;
        double hz = 440;
        constexpr int unmapped = INT32_MIN;
        std::vector<int> mapping;
        if (!kbm.empty ()) {
            size = integer (take (m),0,128);
            lo = integer (take (m),0,127);
            hi = integer (take (m),lo,127);
            middle = integer (take (m),0,127);
            reference = integer (take (m),0,127);
            hz = decimal (take (m));
            require (hz > 0 && hz <= 1e6, "invalid_tuning");
            period = integer (take (m),0,128);
            if (!period) period = n;
            for (int i = 0; i < size; ++i) {
                auto token = take (m);
                mapping.push_back (token == "x" || token == "X" ? unmapped : integer (token,-128,128));
            }
            require (!(m >> extra), "invalid_tuning");
        }
        auto mod = [] (int a,int b) { return (a%b+b)%b; };
        auto degree = [&] (int k) {
            int d = k - middle;
            if (!size) return d;
            int p = mod (d,size);
            return mapping[p] == unmapped ? unmapped : mapping[p] + (d-p)/size * period;
        };
        auto pitch = [&] (int d) {
            int p = mod (d,n);
            return scale[p] + (d-p)/n * scale.back ();
        };
        int ref = degree (reference);
        require (ref != unmapped, "invalid_tuning");
        bool any = false;
        for (int k = 0; k < 128; ++k) {
            int d = degree (k);
            if (k < lo || k > hi || d == unmapped) {
                out.push_back ({-1,0,0});
                continue;
            }
            double f = hz * 1e6 * std::exp2 (pitch (d) - pitch (ref));
            require (f >= 1. && f <= 1e15, "invalid_tuning");
            out.push_back ({d%n ? 1 : 2,d,std::llround (f)});
            any = true;
        }
        require (any, "invalid_tuning");
        return out;
    }
};

Tuning current_tuning () const {
    auto node = session.extra_xml (tuning_node);
    if (!node) return {};
    require (attr (*node,"version") == "1" && node->children ().empty () && node->properties ().size () == 5, "tuning_conflict");
    for (auto k : {"scl","kbm","steps","map"}) require (node->property (k), "tuning_conflict");
    Tuning t {attr (*node,"scl"),attr (*node,"kbm"),attr (*node,"steps"),attr (*node,"map")};
    require ((t.scl.empty () ? t.kbm.empty () && t.steps.empty () : tuning_name (t.scl,".scl") && !t.steps.empty ()) &&
             (t.kbm.empty () ? t.map.empty () : tuning_name (t.kbm,".kbm") && !t.map.empty ()) &&
             t.steps.size () < 16385 && t.map.size () < 16385, "tuning_conflict");
    return t;
}

Json tuning_snapshot () const {
    try {
        auto t = current_tuning ();
        return {{"id",t.id ()},{"scl",t.scl},{"kbm",t.kbm},{"keys",t.keys (session.key ())}};
    } catch (Rejected const&) {
        return nullptr;
    }
}

void set_tuning (Json const& a, uint64_t& revision) {
    can_change_settings ();
    auto before = current_tuning ();
    require (a.contains ("before") && a["before"] == before.id (), "tuning_conflict");
    require (a.contains ("scl") && a["scl"].is_string () && a.contains ("kbm") && a["kbm"].is_string (), "invalid_tuning");
    Tuning next {a["scl"].get<std::string> (),a["kbm"].get<std::string> (),{},{}};
    require ((next.scl.empty () ? next.kbm.empty () : tuning_name (next.scl,".scl")) &&
             (next.kbm.empty () || tuning_name (next.kbm,".kbm")), "invalid_tuning");
    if (!next.scl.empty ()) next.steps = tuning_data (next.scl,true);
    if (!next.kbm.empty ()) next.map = tuning_data (next.kbm,false);
    before.keys (session.key ());
    next.keys (session.key ());
    if (before.id () == next.id ()) return;
    edit ({[this,before,next](double forward) {
        can_change_settings ();
        require (current_tuning ().id () == (forward ? before : next).id (), "tuning_conflict");
        auto node = session.extra_xml (tuning_node,true);
        auto const& t = forward ? next : before;
        node->set_property ("version","1");
        node->set_property ("scl",t.scl);
        node->set_property ("kbm",t.kbm);
        node->set_property ("steps",t.steps);
        node->set_property ("map",t.map);
        session.set_dirty ();
    },0,1},revision);
}
