// SPDX-License-Identifier: GPL-3.0-or-later
// Run only through test_lv2_ui.py in a disposable network and X namespace.
#include <lilv/lilv.h>
#include <lv2/atom/atom.h>
#include <lv2/data-access/data-access.h>
#include <lv2/instance-access/instance-access.h>
#include <lv2/ui/ui.h>
#include <lv2/urid/urid.h>
#include "ardour/lv2_extensions.h"
#include "suil/suil.h"
#ifdef SYSTEM_GTK
#include <gtk/gtk.h>
#else
#include <ytk/ytk.h>
#endif

#include <array>
#include <cmath>
#include <cstring>
#include <cstdlib>
#include <atomic>
#include <X11/Xlib.h>
#include <X11/keysym.h>
#include <X11/extensions/XTest.h>
#include <iostream>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>
#include <unistd.h>

namespace {
void require (bool ok, const std::string& reason)
{
    if (!ok) throw std::runtime_error (reason);
}

// Observe only mapped top levels in the private Xvfb (no window manager).
void windows (KeySym key)
{
    Display* d = XOpenDisplay (nullptr);
    require (d, "missing Xvfb");
    // A splash can vanish during the query.
    XSetErrorHandler ([] (Display*, XErrorEvent*) { return 0; });
    Window root = DefaultRootWindow (d), parent, returned, *children = nullptr;
    unsigned n = 0;
    require (XQueryTree (d, root, &returned, &parent, &children, &n), "XQueryTree");
    Window main = None;
    for (unsigned i = 0; i < n; ++i) {
        Window w = children[i];
        XWindowAttributes attr {};
        if (!XGetWindowAttributes (d, w, &attr) || attr.map_state != IsViewable) continue;
        auto prop = [&] (const char* key) {
            unsigned char* text = nullptr;
            int format;
            Atom type;
            unsigned long count, left;
            XGetWindowProperty (d, w, XInternAtom (d, key, False), 0, 256, False, AnyPropertyType,
                                &type, &format, &count, &left, &text);
            // WM_CLASS is instance\0class\0. Only its first component is relevant.
            std::string result = text && format == 8 ? reinterpret_cast<char*> (text) : "";
            XFree (text);
            return result;
        };
        auto title = prop ("_NET_WM_NAME");
        if (title.empty ()) title = prop ("WM_NAME");
        if (title.find ("Test - ") != std::string::npos) main = w;
        if (!key && prop ("WM_WINDOW_ROLE") == "plugin_ui") {
            std::cout << title.substr (0, title.find (':')) << '\t' << prop ("WM_CLASS")
                      << '\t' << attr.width << 'x' << attr.height << '\n';
        }
    }
    XFree (children);
    if (key) {
        require (main != None, "no DAW Lab main window");
        XSetInputFocus (d, main, RevertToParent, CurrentTime);
        int index = 0;
        for (KeySym k : {KeySym (XK_Control_L), key, key, KeySym (XK_Control_L)}) {
            XTestFakeKeyEvent (d, XKeysymToKeycode (d, k), index++ < 2, 20);
        }
    }
    XCloseDisplay (d);
}

using Node = std::unique_ptr<LilvNode, decltype (&lilv_node_free)>;
Node uri (LilvWorld* w, const char* text) { return Node (lilv_new_uri (w, text), lilv_node_free); }

std::string path (const LilvNode* node)
{
    require (node && lilv_node_is_uri (node), "missing file URI");
    char* p = lilv_file_uri_parse (lilv_node_as_uri (node), nullptr);
    require (p, "invalid LV2 file URI");
    std::string result (p);
    lilv_free (p);
    return result;
}

struct Host {
    std::map<std::string, uint32_t> ids, ports;
    std::atomic_uint redraws = 0, writes = 0;

    static uint32_t map (void* data, const char* key) {
        auto& m = static_cast<Host*> (data)->ids;
        return m.emplace (key, m.size () + 1).first->second;
    }
    static void redraw (void* data) { ++static_cast<Host*> (data)->redraws; }
    static uint32_t index (void* data, const char* key) {
        auto& ports = static_cast<Host*> (data)->ports;
        auto p = ports.find (key);
        return p == ports.end () ? LV2UI_INVALID_PORT_INDEX : p->second;
    }
    static void write (void* data, uint32_t, uint32_t, uint32_t, const void*) {
        ++static_cast<Host*> (data)->writes;
    }
};

constexpr unsigned frames = 256;
constexpr unsigned atom_bytes = 256 * 1024;

struct Port {
    bool input = false, audio = false, atom = false;
    float control = 0;
    std::vector<float> samples;
    std::vector<uint64_t> events;
};

using Stereo = std::array<double, 2>;
Stereo process (LilvInstance* instance, std::vector<Port>& ports, Host& host)
{
    Stereo energy {};
    for (unsigned block = 0; block < 40; ++block) {
        for (auto& port : ports) {
            if (port.atom) {
                auto* seq = reinterpret_cast<LV2_Atom_Sequence*> (port.events.data ());
                seq->atom.type = Host::map (&host, port.input ? LV2_ATOM__Sequence : LV2_ATOM__Chunk);
                seq->atom.size = port.input ? sizeof (seq->body) : atom_bytes - sizeof (LV2_Atom);
                seq->body = {};
            } else if (port.audio) {
                for (unsigned i = 0; i < frames; ++i) {
                    port.samples[i] = port.input ? .04f * std::sin (i * .09817477f) : 0;
                }
            }
        }
        lilv_instance_run (instance, frames);
        if (block < 32) continue; // settle gain ramps
        unsigned channel = 0;
        for (const auto& port : ports) {
            if (!port.audio || port.input) continue;
            for (float v : port.samples) {
                require (std::isfinite (v), "non-finite output");
                energy.at (channel) += v * v;
            }
            ++channel;
        }
    }
    for (double& e : energy) {
        require (e > 0 && std::isfinite (e), "silent or invalid DSP channel");
        e = std::sqrt (e / (8 * frames));
    }
    return energy;
}

void show (const LilvUI* ui, const char* type, const char* plugin, LilvInstance* instance,
           Host& host, LV2_Feature& map, const std::vector<Port>& ports)
{
    const auto binary = path (lilv_ui_get_binary_uri (ui));
    const auto bundle = path (lilv_ui_get_bundle_uri (ui));
    const char* id = lilv_node_as_uri (lilv_ui_get_uri (ui));
    const bool present = access (binary.c_str (), R_OK) == 0;
    std::cout << "request\t" << id << '\t' << type << '\t' << binary << '\t' << present << std::endl;
#ifndef SYSTEM_GTK
    // Do not mix a third-party system GTK2 editor with YTK in this process.
    if (!std::strcmp (type, LV2_UI__GtkUI) && present) {
        std::cout << "editor\tgtk2-process\n";
        return;
    }
#else
    require (!std::strcmp (type, LV2_UI__GtkUI), "expected native GTK2");
#endif
    require (gtk_init_check (nullptr, nullptr), "Xvfb connection");
    auto* window = gtk_window_new (GTK_WINDOW_TOPLEVEL);
    auto* parent = gtk_alignment_new (0, 0, 1, 1);
    gtk_container_add (GTK_CONTAINER (window), parent);
    gtk_widget_show_all (window);
    SuilHost* h = suil_host_new (Host::write, Host::index, nullptr, nullptr);
    LV2_Extension_Data_Feature ext {lilv_instance_get_descriptor (instance)->extension_data};
    LV2_Feature data {LV2_DATA_ACCESS_URI, &ext};
    LV2_Feature access_instance {LV2_INSTANCE_ACCESS_URI, lilv_instance_get_handle (instance)};
    LV2_Feature container {LV2_UI__parent, parent};
    const LV2_Feature* features[] = {&map, &data, &access_instance, &container, nullptr};
    auto* view = suil_instance_new (h, &host, LV2_UI__GtkUI, plugin, id, type, bundle.c_str (),
                                    binary.c_str (), features);
    if (!present) {
        require (!view, "UI loaded from outside the bundle");
        std::cout << "editor\tmissing-binary\n";
    } else {
        require (view, "Suil could not instantiate the advertised UI");
        auto* widget = static_cast<GtkWidget*> (suil_instance_get_widget (view));
        require (widget && GTK_IS_WIDGET (widget), "no GtkWidget from Suil");
        if (!gtk_bin_get_child (GTK_BIN (parent))) gtk_container_add (GTK_CONTAINER (parent), widget);
        gtk_widget_show_all (window);
        for (unsigned i = 0; i < ports.size (); ++i) {
            if (!ports[i].atom && !ports[i].audio)
                suil_instance_port_event (view, i, sizeof (float), 0, &ports[i].control);
        }
        for (int i = 0; i < 50; ++i) {
            for (int n = 0; n < 100 && gtk_events_pending (); ++n) gtk_main_iteration_do (false);
            g_usleep (10000);
        }
        GtkAllocation a;
        gtk_widget_get_allocation (widget, &a);
        require (gtk_widget_get_mapped (widget) && a.width > 40 && a.height > 40,
                 "unmapped or empty Suil widget");
        std::cout << "editor\tmapped\t" << G_OBJECT_TYPE_NAME (widget) << '\t'
                  << a.width << 'x' << a.height << "\twrite_callbacks=" << host.writes << std::endl;
        suil_instance_free (view);
    }
    gtk_widget_destroy (window);
    suil_host_free (h);
}

void test (LilvWorld* w, const char* id, const char* gain, float value)
{
    const LilvPlugin* p = lilv_plugins_get_by_uri (lilv_world_get_all_plugins (w), uri (w, id).get ());
    require (p, std::string ("not discovered: ") + id);
    std::cout << "plugin\t" << id << '\t' << path (lilv_plugin_get_library_uri (p)) << std::endl;
    Host host;
    LV2_URID_Map mapper {&host, Host::map};
    LV2_Inline_Display queue {&host, Host::redraw};
    LV2_Feature map {LV2_URID__map, &mapper}, draw {LV2_INLINEDISPLAY__queue_draw, &queue};
    const LV2_Feature* features[] = {&map, &draw, nullptr};
    const auto n = lilv_plugin_get_num_ports (p);
    require (n > 0 && n < 2048, "bad port count");
    std::vector<Port> ports (n);
    std::vector<float> defaults (n);
    lilv_plugin_get_port_ranges_float (p, nullptr, nullptr, defaults.data ());
    std::unique_ptr<LilvInstance, decltype (&lilv_instance_free)>
        dsp (lilv_plugin_instantiate (p, 48000, features), lilv_instance_free);
    require (dsp != nullptr, "DSP instantiate failed");
    unsigned inputs = 0, outputs = 0, controls = 0;
    for (unsigned i = 0; i < n; ++i) {
        const LilvPort* lp = lilv_plugin_get_port_by_index (p, i);
        require (lp, "missing port");
        auto is = [&](const char* klass) { return lilv_port_is_a (p, lp, uri (w, klass).get ()); };
        host.ports.emplace (lilv_node_as_string (lilv_port_get_symbol (p, lp)), i);
        auto& port = ports[i];
        port.input = is (LV2_CORE__InputPort);
        if (is (LV2_CORE__AudioPort)) {
            port.audio = true;
            port.samples.resize (frames);
            ++(port.input ? inputs : outputs);
            lilv_instance_connect_port (dsp.get (), i, port.samples.data ());
        } else if (is (LV2_ATOM__AtomPort)) {
            port.atom = true;
            port.events.resize (atom_bytes / sizeof (uint64_t));
            lilv_instance_connect_port (dsp.get (), i, port.events.data ());
        } else {
            require (is (LV2_CORE__ControlPort), "unknown port type");
            controls += port.input;
            port.control = std::isfinite (defaults[i]) ? defaults[i] : 0;
            lilv_instance_connect_port (dsp.get (), i, &port.control);
        }
    }
    require (inputs == 2 && outputs == 2 && controls, "expected stereo and controls");
    auto& knob = ports.at (host.ports.at (gain));
    require (knob.input && !knob.audio && !knob.atom, "not a control");
    lilv_instance_activate (dsp.get ());
    const auto before = process (dsp.get (), ports, host);
    knob.control = value;
    const auto after = process (dsp.get (), ports, host);
    std::cout << "dsp\t" << controls << '\t' << gain;
    for (size_t i = 0; i < before.size (); ++i) {
        require (after[i] > 1.5 * before[i] && after[i] < 2.5 * before[i], "unexpected gain");
        std::cout << '\t' << before[i] << '\t' << after[i];
    }
    std::cout << std::endl;

    const bool declared = lilv_plugin_has_extension_data (p, uri (w, LV2_INLINEDISPLAY__interface).get ());
    const bool repaint = lilv_plugin_has_feature (p, uri (w, LV2_INLINEDISPLAY__queue_draw).get ());
    auto* display = static_cast<const LV2_Inline_Display_Interface*> (
        lilv_instance_get_extension_data (dsp.get (), LV2_INLINEDISPLAY__interface));
    require (declared == bool (display), "inline metadata/implementation mismatch");
    std::cout << "inline\t" << declared << '\t' << repaint << '\t' << host.redraws;
    if (display) {
        require (display->render, "missing inline function");
        auto* image = display->render (lilv_instance_get_handle (dsp.get ()), 192, 96);
        require (image && image->data && image->width > 0 && image->width <= 192 &&
                 image->height > 0 && image->height <= 96 && image->stride >= image->width * 4,
                 "bad inline surface");
        bool varied = false;
        for (int y = 0; y < image->height; ++y)
            for (int x = 0; x < image->width; ++x)
                varied |= std::memcmp (image->data, image->data + y * image->stride + x * 4, 4) != 0;
        require (varied, "empty inline render");
        std::cout << '\t' << image->width << 'x' << image->height;
    }
    std::cout << std::endl;

    // Same Linux preference as libs/ardour/lv2_plugin.cc: X11, then supported UI.
    const auto gtk = uri (w, LV2_UI__GtkUI), x11 = uri (w, LV2_UI__X11UI);
    std::unique_ptr<LilvUIs, decltype (&lilv_uis_free)> uis (lilv_plugin_get_uis (p), lilv_uis_free);
    const LilvUI* selected = nullptr;
    const LilvNode* type = nullptr;
    for (bool prefer_x11 : {true, false}) {
        LILV_FOREACH (uis, it, uis.get ()) {
            const LilvUI* ui = lilv_uis_get (uis.get (), it);
            if (prefer_x11 && !lilv_ui_is_a (ui, x11.get ())) continue;
            const auto rank = lilv_ui_is_supported (ui, suil_ui_supported, gtk.get (), &type);
            if (!rank) continue;
            selected = ui;
            std::cout << "suil\t" << rank << std::endl;
            break;
        }
        if (selected) break;
    }
    if (selected) {
        auto* required = lilv_world_find_nodes (w, lilv_ui_get_uri (selected),
                                                uri (w, LV2_CORE__requiredFeature).get (), nullptr);
        LILV_FOREACH (nodes, it, required)
            std::cout << "ui-required\t" << lilv_node_as_uri (lilv_nodes_get (required, it)) << std::endl;
        lilv_nodes_free (required);
        show (selected, lilv_node_as_uri (type), id, dsp.get (), host, map, ports);
    } else {
        require (!lilv_uis_size (uis.get ()), "UI advertised but no supported type");
        std::cout << "editor\tno-ui\n";
    }
    lilv_instance_deactivate (dsp.get ());
}
} // namespace

int main (int argc, char** argv)
{
    try {
        require (getenv ("DAWLAB_LV2_SANDBOX") && !access ("/probe", X_OK),
                 "use test_lv2_ui.py");
        if (argc == 2) {
            const std::string action = argv[1];
            if (action == "--windows") windows (NoSymbol);
            else if (action == "--save") windows (XK_s);
            else if (action == "--quit") windows (XK_q);
            else throw std::runtime_error ("unknown window action");
            return 0;
        }
        require (argc == 4, "expected plugin URI, gain symbol and value");
        std::unique_ptr<LilvWorld, decltype (&lilv_world_free)> w (lilv_world_new (), lilv_world_free);
        lilv_world_load_all (w.get ());
        test (w.get (), argv[1], argv[2], std::stof (argv[3]));
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "LV2 probe: " << e.what () << std::endl;
        return 1;
    }
}
