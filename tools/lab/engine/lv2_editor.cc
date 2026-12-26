// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-04. Isolated LV2 UI, no DSP, JACK client or access to the engine.
// The only data path is a socket inherited on fd 0 with scalar LV2 controls
// and read-only, relocatable numeric Atom graphics from LSP.
#include <lv2/ui/ui.h>
#include "../../../gtk2_ardour/lv2_external_ui.h"
#include <lv2/options/options.h>
#include <lv2/parameters/parameters.h>
#include <lv2/atom/atom.h>
#ifdef DAWLAB_GTK2
#include <gtk/gtk.h>
#include <clocale>
#include <set>
#endif
#include <X11/Xlib.h>
#include <X11/keysym.h>
#include <sys/socket.h>
#include <sys/prctl.h>
#include <unistd.h>
#include <poll.h>
#include <dlfcn.h>
#include <cmath>
#include <csignal>
#include <cstdio>
#include <cstring>
#include <cstdlib>
#include <X11/Xatom.h>
#include <filesystem>
#include <map>
#include <string>
#include <deque>
#include <stdexcept>
#include "dawlab_kit.h"
namespace fs = std::filesystem;
namespace {
std::string insert_title(std::string title) {
    auto label = std::getenv("DAWLAB_INSERT_LABEL");
    if (label && *label) title += "  ·  " + std::string(label);
    return title;
}
int cascade() {
    const char* s = std::getenv("DAWLAB_EDITOR_CASCADE");
    return s && s[0] >= '0' && s[0] <= '7' && s[1] == 0 ? s[0] - '0' : 0;
}
struct Host {
    Display *display;
    Window window;
    std::deque<std::string> uris;
    std::map<unsigned, float> edits;
    bool closed = false;
    bool updating = false;
    bool pressed = false;
    bool raise = false;
    static uint32_t map(void *context, const char *uri) {
        auto &table = static_cast<Host *>(context)->uris;
        for (unsigned j = 0; j < table.size(); ++j)
            if (table[j] == uri)
                return j + 1;
        if (table.size() >= 65536)
            return 0;
        table.emplace_back(uri);
        return table.size();
    }
    static const char *unmap(void *context, uint32_t id) {
        auto &table = static_cast<Host *>(context)->uris;
        return id && id <= table.size() ? table[id - 1].c_str() : nullptr;
    }
    static int resize(void *context, int width, int height) {
        auto &h = *static_cast<Host *>(context);
        if (width < 32 || height < 32 || width > 8192 || height > 8192)
            return 1;
        XResizeWindow(h.display, h.window, width, height);
        XFlush(h.display);
        return 0;
    }
    static void change(void *context, uint32_t port, uint32_t size, uint32_t format, const void *buffer) {
        auto &host = *static_cast<Host *>(context);
        if (host.updating || format || size != sizeof(float) || !buffer || port > 65535)
            return;
        float value;
        std::memcpy(&value, buffer, sizeof value);
        if (std::isfinite(value))
            host.edits[port] = value;
    }
    bool graph(const LV2UI_Descriptor* desc, LV2UI_Handle ui, char* packet, size_t count) {
        auto word = [](const char* p) {
            uint32_t v;
            memcpy(&v, p, 4);
            return v;
        };
        auto port = word(packet + 4), size = word(packet + 8), n = word(packet + 12);
        if (port >= 4096 || size < 16 || size > 163840 || n > 512 || count < 16 + size)
            return false;
        char* body = packet + 16;
        if (word(body) != size - 8)
            return false;
        size_t pos = 16 + size;
        for (unsigned i = 0; i < n; ++i) {
            if (count - pos < 8)
                return false;
            auto off = word(packet + pos), len = word(packet + pos + 4);
            pos += 8;
            if (off > size - 4 || off % 4 || !len || len > 512 || len > count - pos)
                return false;
            auto replacement = map(this, std::string(packet + pos, len).c_str());
            if (!replacement)
                return false;
            memcpy(body + off, &replacement, 4);
            pos += len;
        }
        if (pos != count)
            return false;
        updating = true;
        desc->port_event(ui, port, size, map(this, LV2_ATOM__eventTransfer), body);
        updating = false;
        return true;
    }
    bool receive(const LV2UI_Descriptor *desc, LV2UI_Handle ui) {
        alignas(8) char packet[180225];
        unsigned delivered = 0;
        for (unsigned i = 0; i < 48; ++i) {
            auto count = recv(0, packet, sizeof(packet) - 1, MSG_DONTWAIT);
            if (count < 0 && (errno == EAGAIN || errno == EINTR))
                break;
            if (count <= 0 || (count == 4 && !memcmp(packet, "quit", 4)))
                return false;
            if (count == 5 && !memcmp(packet, "raise", 5)) {
                raise = true;
                continue;
            }
            uint32_t magic = 0;
            if (count >= 16)
                memcpy(&magic,packet,4);
            if (magic == 0x314d564c) {
                if (graph(desc,ui,packet,count))
                    ++delivered;
                continue;
            }
            packet[count] = '\0';
            char *next = packet;
            unsigned port;
            int n;
            float value;
            updating = true;
            while (sscanf(next, "%u %f%n", &port, &value, &n) == 2 && n > 0) {
                if (port <= 65535 && std::isfinite(value))
                    desc->port_event(ui, port, sizeof value, 0, &value);
                next += n;
            }
            updating = false;
        }
        if (delivered) {
            auto ack=std::string("graphs ")+std::to_string(delivered);
            send(0,ack.data(),ack.size(),MSG_NOSIGNAL|MSG_DONTWAIT);
        }
        return true;
    }
    void flush() {
        // Old LV2 editors do not always implement ui:touch. Coalesce successive
        // scalar writes until the user lets go, even during a long pause.
        if (pressed || !edits.empty()) {
            Window root, child;
            int x, y, wx, wy;
            unsigned mask = 0;
            bool down = XQueryPointer(display, DefaultRootWindow(display), &root, &child,
                                      &x, &y, &wx, &wy, &mask) &&
                        (mask & (Button1Mask | Button2Mask | Button3Mask));
            if (down != pressed) {
                if (send(0, down ? "down" : "lift", 4, MSG_DONTWAIT | MSG_NOSIGNAL) != 4)
                    return;
                pressed = down;
            }
        }
        while (!edits.empty()) {
            auto it = edits.begin();
            char buf[64];
            int n = snprintf(buf, sizeof buf, "%u %.9g", it->first, it->second);
            if (send(0, buf, n, MSG_DONTWAIT | MSG_NOSIGNAL) != n)
                return;
            edits.erase(it);
        }
    }
};
#ifdef DAWLAB_GTK2
#include "gtk_editor.inc.h"
#else
int run(std::string const &plugin) {
    const std::string prefix = "http://lsp-plug.in/plugins/lv2/";
    auto root = dawlab_kit(fs::canonical("/proc/self/exe").parent_path());
    if (root.empty())
        return 3;
    auto overlays = root / "share/dawlab/editors";
    fs::path bundle, file;
    std::string ui_uri;
    bool external = plugin.find(prefix) != 0;
    if (!external) {
        bundle = root / "lib/ardour9/LV2/lsp-plugins.lv2";
        file = bundle / "lsp-plugins-lv2ui.so";
        ui_uri = "http://lsp-plug.in/ui/lv2/" + plugin.substr(prefix.size());
    } else if (plugin == "http://calf.sourceforge.net/plugins/Compressor" ||
               plugin == "http://calf.sourceforge.net/plugins/Deesser") {
        bool comp = plugin == "http://calf.sourceforge.net/plugins/Compressor";
        std::string slug = comp ? "compressor" : "deesser";
        bundle = overlays / (comp ? "calf" : "deesser") / "lv2" / ("dawlab-" + slug + "-ui.lv2");
        file = bundle / (slug + "-ui.so");
        ui_uri = "urn:dawlab:calf-" + slug + ":external-v1";
    } else if (plugin == "http://eq10q.sourceforge.net/eq/eq10qs") {
        bundle = overlays / "eq10q/lv2/dawlab-eq10q-ui.lv2";
        file = bundle / "eq10q-external.so";
        ui_uri = "urn:dawlab:eq10qs:external-v1";
    } else
        return 2;
    if (fs::canonical(file) != file)
        return 3;
    auto lib = dlopen(file.c_str(), RTLD_LOCAL | RTLD_NOW);
    if (!lib)
        throw std::runtime_error(dlerror());
    auto get = reinterpret_cast<LV2UI_DescriptorFunction>(dlsym(lib, "lv2ui_descriptor"));
    if (!get)
        return 4;
    const LV2UI_Descriptor *desc = nullptr;
    for (unsigned i = 0; i < 4096; ++i) {
        auto ui = get(i);
        if (!ui)
            break;
        if (ui_uri == ui->URI) {
            desc = ui;
            break;
        }
    }
    if (!desc || !desc->port_event || !desc->extension_data)
        return 5;
    auto idle = static_cast<const LV2UI_Idle_Interface *>(desc->extension_data(LV2_UI__idleInterface));
    if (!idle)
        return 6;
    auto display = XOpenDisplay(nullptr);
    if (!display)
        return 7;
    Window window =
        XCreateSimpleWindow(display, DefaultRootWindow(display), 100 + 42*cascade(), 110 + 58*cascade(), 700, 460, 0, 0, 0x202020);
    if (!external) {
        auto title = insert_title("DAW Lab - LSP / " + plugin.substr(prefix.size()));
        XStoreName(display, window, title.c_str());
        XChangeProperty(display,window,XInternAtom(display, "_NET_WM_NAME", False),
                        XInternAtom(display,"UTF8_STRING",False),8,PropModeReplace,
                        reinterpret_cast<unsigned char const*>(title.data()),title.size());
    }
    Atom close = XInternAtom(display, "WM_DELETE_WINDOW", False);
    XSetWMProtocols(display, window, &close, 1);
    XSelectInput(display, window, StructureNotifyMask | KeyPressMask);
    XSync(display, False);
    Host h{display, window, {}, {}};
    LV2_URID_Map mapper{&h, Host::map};
    LV2_URID_Unmap unmapper{&h, Host::unmap};
    LV2UI_Resize resize{&h, Host::resize};
    LV2_Feature parent{LV2_UI__parent, reinterpret_cast<void *>(window)};
    LV2_Feature map{LV2_URID__map, &mapper}, unmap{LV2_URID__unmap, &unmapper};
    LV2_Feature sizing{LV2_UI__resize, &resize}, idling{LV2_UI__idleInterface, nullptr};
    lv2_external_ui_host handler{[](void *ctx) { static_cast<Host *>(ctx)->closed = true; }, "DAW Lab"};
    LV2_Feature ext{LV2_EXTERNAL_UI_KX__Host, &handler};
    const LV2_Feature *features[] = {&parent, &map, &unmap, &sizing, &idling, nullptr};
    const LV2_Feature *peer[] = {&map, &unmap, &ext, nullptr};
    LV2UI_Widget widget = nullptr;
    const std::string dir = bundle.string() + "/";
    auto ui = desc->instantiate(desc, plugin.c_str(), dir.c_str(), Host::change, &h, &widget,
                                external ? peer : features);
    if (!ui || !widget)
        return 8;
    h.edits.clear();
    if (external) {
        auto ui_window = static_cast<lv2_external_ui *>(widget);
        ui_window->show(ui_window);
    } else {
        auto child = reinterpret_cast<Window>(widget);
        XWindowAttributes attr{};
        if (XGetWindowAttributes(display, child, &attr))
            Host::resize(&h, attr.width, attr.height);
        XMapWindow(display, child);
        XMapRaised(display, window);
        XFlush(display);
    }
    if (send(0, "ready", 5, MSG_NOSIGNAL) != 5)
        return 9;
    bool running = true;
    while (running) {
        while (XPending(display)) {
            XEvent ev{};
            XNextEvent(display, &ev);
            if ((ev.type == ClientMessage && static_cast<Atom>(ev.xclient.data.l[0]) == close) ||
                ev.type == DestroyNotify || (ev.type == KeyPress && XLookupKeysym(&ev.xkey, 0) == XK_Escape))
                running = false;
        }
        if (!running || !h.receive(desc, ui) || idle->idle(ui) || h.closed)
            break;
        if (h.raise) {
            h.raise = false;
            if (external) {
                auto peer_window = static_cast<lv2_external_ui *>(widget);
                peer_window->show(peer_window);
            } else {
                XMapRaised(display, window);
                XEvent event{};
                event.xclient.type = ClientMessage;
                event.xclient.window = window;
                event.xclient.message_type = XInternAtom(display, "_NET_ACTIVE_WINDOW", False);
                event.xclient.format = 32;
                event.xclient.data.l[0] = 1;
                XSendEvent(display, DefaultRootWindow(display), False,
                           SubstructureRedirectMask | SubstructureNotifyMask, &event);
                XFlush(display);
            }
        }
        h.flush();
        pollfd fds[] = {{ConnectionNumber(display), POLLIN, 0}, {0, POLLIN, 0}};
        poll(fds, 2, 16);
        if (fds[1].revents & (POLLERR | POLLHUP))
            break;
    }
    desc->cleanup(ui);
    XDestroyWindow(display, window);
    XCloseDisplay(display);
    return 0;
}
#endif
} // namespace
int main(int argc, char **argv) {
    if (argc != 2 || prctl(PR_SET_PDEATHSIG, SIGTERM) != 0 || getppid() == 1)
        return 1;
    try {
        return run(argv[1]);
    } catch (std::exception const &e) {
        fprintf(stderr, "LV2 UI: %s\n", e.what());
        return 10;
    }
}
