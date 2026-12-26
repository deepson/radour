// SPDX-License-Identifier: GPL-3.0-or-later
#include <gdk/gdkx.h>
// HOST-04. Only loaded by the separate GTK2 executable. The client never
// links GTK and the process hosting libardour never loads an editor library.
struct CalfResources {
    fs::path directory;
    // The pinned Calf UI looks up layouts under /proc/self/cwd/share/calf.
    // Reuse the read-only assets of the corresponding bundled DSP bank.
    void prepare(fs::path const &source, std::string const &layout) {
        if (fs::canonical(source) != source || !fs::is_regular_file(source / "gui" / (layout + ".xml")))
            throw std::runtime_error("missing Calf layout");
        char pattern[] = "/tmp/dawlab-gtk-XXXXXX";
        if (!mkdtemp(pattern))
            throw std::runtime_error("cannot set up Calf layout");
        directory = pattern;
        fs::create_directory(directory / "share");
        fs::create_directory_symlink(source, directory / "share/calf");
        fs::current_path(directory);
    }
    ~CalfResources() {
        if (directory.empty())
            return;
        std::error_code ec;
        fs::current_path("/", ec);
        fs::remove(directory / "share/calf", ec);
        fs::remove(directory / "share", ec);
        fs::remove(directory, ec);
    }
};
static gboolean dismiss(GtkWidget *, GdkEvent *, gpointer data) {
    static_cast<Host *>(data)->closed = true;
    return TRUE; // do not destroy the widget before LV2UI cleanup
}
static gboolean key(GtkWidget *, GdkEventKey *ev, gpointer data) {
    if (ev->keyval != XK_Escape)
        return FALSE;
    return dismiss(nullptr, nullptr, data);
}
int run(std::string const &plugin) {
    auto root = dawlab_kit(fs::canonical("/proc/self/exe").parent_path());
    if (root.empty())
        return 3;
    auto overlays = root / "share/dawlab/editors";
    auto slash = plugin.rfind('/');
    if (slash == std::string::npos)
        return 2;
    auto model = plugin.substr(slash + 1);
    auto prefix = plugin.substr(0, slash + 1);
    const std::set<std::string> calf{"Compressor", "Deesser", "Exciter", "Limiter", "Reverb",
                                     "Saturator", "TapeSimulator", "VintageDelay"};
    const std::set<std::string> eq{"eq4qm", "eq4qs", "eq10qm", "eq10qs"};
    CalfResources assets;
    std::string uri, title, dir;
    fs::path file;
    if (prefix == "http://calf.sourceforge.net/plugins/" && calf.count(model)) {
        auto slug = model;
        for (auto &ch : slug)
            ch = g_ascii_tolower(ch);
        if (slug == "compressor" || slug == "deesser") {
            auto bundle = overlays / (slug == "compressor" ? "calf" : "deesser") / "lv2"
                          / ("dawlab-" + slug + "-ui.lv2");
            if (fs::canonical(bundle) != bundle)
                return 3;
            fs::current_path(bundle);
            file = bundle / "libcalflv2gui.so";
        } else {
            assets.prepare(root / "lib/ardour9/LV2/calf.lv2/resources", slug);
            file = fs::canonical("/proc/self/exe").parent_path() / "dawlab-calf-ui.so";
        }
        uri = "http://calf.sourceforge.net/plugins/gui/gtk2-gui";
        title = "Calf " + model;
        dir = "/proc/self/cwd/";
    } else if (prefix == "http://eq10q.sourceforge.net/eq/" && eq.count(model)) {
        auto gui = overlays / "eq10q/lv2/dawlab-eq10q-ui.lv2/gui";
        file = gui / "eq10q_gui.so";
        uri = "http://eq10q.sourceforge.net/eq/eq10q/gui";
        title = "EQ10Q · " + model;
        dir = gui.string() + "/";
    } else {
        return 2;
    }
    if (fs::canonical(file) != file || !gtk_init_check(nullptr, nullptr))
        return 3;
    std::setlocale(LC_NUMERIC, "C");
    auto lib = dlopen(file.c_str(), RTLD_LOCAL | RTLD_NOW);
    if (!lib)
        throw std::runtime_error(dlerror());
    auto get = reinterpret_cast<LV2UI_DescriptorFunction>(dlsym(lib, "lv2ui_descriptor"));
    auto desc = get ? get(0) : nullptr;
    if (!desc || uri != desc->URI || !desc->instantiate || !desc->cleanup || !desc->port_event)
        return 4;
    Host h{GDK_DISPLAY(), 0, {}, {}};
    LV2_URID_Map mapper{&h, Host::map};
    LV2_URID_Unmap unmapper{&h, Host::unmap};
    LV2_Feature map{LV2_URID__map, &mapper}, unmap{LV2_URID__unmap, &unmapper};
    const LV2_Feature *features[] = {&map, &unmap, nullptr};
    LV2UI_Widget widget = nullptr;
    auto win = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(win), insert_title("DAW Lab - " + title).c_str());
    if (int n = cascade())
        gtk_window_move(GTK_WINDOW(win), 100 + 42*n, 110 + 58*n);
    g_signal_connect(win, "delete-event", G_CALLBACK(dismiss), &h);
    g_signal_connect(win, "key-press-event", G_CALLBACK(key), &h);
    auto ui = desc->instantiate(desc, plugin.c_str(), dir.c_str(), Host::change, &h, &widget, features);
    if (!ui || !widget || !GTK_IS_WIDGET(widget))
        return 5;
    gtk_container_add(GTK_CONTAINER(win), GTK_WIDGET(widget));
    gtk_widget_show_all(win);
    gtk_window_present(GTK_WINDOW(win));
    h.edits.clear();
    if (send(0, "ready", 5, MSG_NOSIGNAL) != 5)
        return 6;
    while (!h.closed && h.receive(desc, ui)) {
        if (h.raise) {
            gtk_window_present(GTK_WINDOW(win));
            h.raise = false;
        }
        for (int i = 0; i < 128 && gtk_events_pending(); ++i)
            gtk_main_iteration_do(FALSE);
        // The last Calf Compressor ratio detent is a sentinel outside its TTL range.
        if (auto it = h.edits.find(11); model == "Compressor" && it != h.edits.end() && it->second == 4294967296.f)
            it->second = 20;
        h.flush();
        pollfd fd{0, POLLIN, 0};
        poll(&fd, 1, 12);
        if (fd.revents & (POLLERR | POLLHUP))
            break;
    }
    desc->cleanup(ui);
    gtk_widget_destroy(win);
    return 0;
}
