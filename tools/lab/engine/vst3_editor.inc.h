// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-04/06. A disposable editor process with its own X11 + GLib loop.
// ARDOUR's VST3PI is the IPlugFrame, IComponentHandler and parameter
// adapter. No JACK client, session path or session audio. LSP renders
// control curves in short bursts on a separate, silent instance.
// See gtk2_ardour/vst3_x11_plugin_ui.cc and libs/ardour/vst3_plugin.cc.
#include "ardour/vst3_module.h"
#include "ardour/vst3_plugin.h"
#include <sys/prctl.h>
#include <sys/socket.h>
#include <X11/Xlib.h>
#include <X11/Xatom.h>
#include <X11/keysym.h>
#include <mutex>

namespace {
struct VstControls {
    using PI = Steinberg::VST3PI;
    std::mutex guard;
    std::map<uint32_t,float> changes;
    std::set<uint32_t> touched;
    bool updating = false;
    bool pressed = false;
    bool local_curve = false;
    LspDisplay::Remote remote;
    int refresh = 0;
    std::map<uint32_t,float> curve_edits;
    // VST3PI has already converted normalized values into physical
    // controls. For example LSP Output gain may legitimately exceed 1.
    std::vector<std::pair<float,float>> ranges;
    bool valid_value (unsigned p,float v) const {
        return p<ranges.size () && std::isfinite (v) &&
            v>=ranges[p].first && v<=ranges[p].second;
    }
    int width = 0, height = 0;

    void resize (int w, int h) {
        if (w < 32 || h < 32 || w > 8192 || h > 8192) return;
        std::lock_guard<std::mutex> lock (guard);
        width = w;
        height = h;
    }

    void change (PI::ParameterChange type, uint32_t port, float value) {
        if (port >= ranges.size ()) return;
        std::lock_guard<std::mutex> lock (guard);
        if (updating) return;
        if (type == PI::BeginGesture) touched.insert (port);
        if (type == PI::EndGesture) touched.erase (port);
        if (type == PI::ValueChange && valid_value (port,value)) {
            changes[port] = value;
            if (local_curve) curve_edits[port]=value;
        }
    }

    bool receive (PI& plug, bool& raise) {
        for (unsigned i = 0; i < 32; ++i) {
            char packet[LspDisplay::capacity+1];
            auto count = recv (0,packet,sizeof(packet)-1,MSG_DONTWAIT | MSG_TRUNC);
            if (count>=ssize_t (sizeof (packet))) return false;
            if (count < 0 && (errno == EAGAIN || errno == EINTR)) break;
            if (count <= 0) return false;
            if (count>=4 && !memcmp (packet,"LSP3",4)) {
                if (local_curve) remote.deliver (plug.component_messages (),packet,count);
                continue;
            }
            packet[count] = 0;
            if (!strcmp (packet,"quit")) return false;
            if (!strcmp (packet,"raise")) { raise = true; continue; }
            unsigned port;
            float value;
            int n;
            bool changed=false;
            for (char* next = packet; sscanf (next,"%u %f%n",&port,&value,&n)==2 && n>0; next += n) {
                if (!valid_value (port,value)) continue;
                {
                    std::lock_guard<std::mutex> lock (guard);
                    if (touched.count (port) || changes.count (port)) continue;
                    updating = true;
                }
                if (local_curve) refresh=8;
                plug.set_parameter (port,value,0,local_curve);
                changed=true;
            }
            // Iterates all ports. Do this once per message, including
            // when the initial snapshot has hundreds of controls.
            if (changed) {
                plug.update_contoller_param ();
                std::lock_guard<std::mutex> lock (guard);
                updating = false;
            }
        }
        return true;
    }

    // LSP computes transfer curves on the component side. Wake that
    // isolated copy briefly on controller changes, with silence only.
    // No disk or session signal is connected to this process.
    void draw_curve (PI& plug) {
        if (!local_curve || remote.live ()) return;
        std::map<uint32_t,float> input;
        {
            std::lock_guard<std::mutex> lock (guard);
            curve_edits.swap (input);
        }
        if (!input.empty ()) refresh=8;
        if (!refresh) return;
        --refresh;
        for (auto const& c:input) plug.set_parameter (c.first,c.second,0,true,true);
        float zero[4][1024]={};
        float* ins[]={zero[0],zero[1]};
        float* outs[]={zero[2],zero[3]};
        plug.process (ins,outs,1024);
    }

    void flush (Display* display, ::Window window) {
        std::lock_guard<std::mutex> lock (guard);
        if (width && height) {
            XResizeWindow (display,window,width,height);
            XFlush (display);
            width = height = 0;
        }
        if (remote.received) {
            char b[48];
            int n=snprintf (b,sizeof(b),"graphs %u",remote.received);
            if (send (0,b,n,MSG_DONTWAIT | MSG_NOSIGNAL)==n) remote.received=0;
        }
        if (pressed != !touched.empty ()) {
            if (send (0,pressed ? "lift" : "down",4,MSG_DONTWAIT | MSG_NOSIGNAL) != 4) return;
            pressed = !pressed;
        }
        while (!changes.empty ()) {
            auto it = changes.begin ();
            char buf[64];
            int n = snprintf (buf,sizeof(buf),"%u %.9g",it->first,it->second);
            if (send (0,buf,n,MSG_DONTWAIT | MSG_NOSIGNAL) != n) return;
            changes.erase (it);
        }
    }
};

int run_vst3_editor (std::string const& uid) {
    using namespace Steinberg;
    auto spec=studio_vst (uid);
    if (!spec || prctl (PR_SET_PDEATHSIG,SIGTERM) || getppid () == 1) return 2;
    auto env = [] (const char* k) { auto s=getenv (k); return std::string (s?s:""); };
    auto display_name = env ("DISPLAY");
    auto authority = env ("XAUTHORITY");
    // Match Xlib's implicit ~/.Xauthority before switching to a private HOME.
    if (authority.empty () && !env ("HOME").empty ()) {
        auto fallback = fs::path (env ("HOME")) / ".Xauthority";
        if (fs::is_regular_file (fallback)) authority = fallback.string ();
    }
    auto label = env ("DAWLAB_INSERT_LABEL");
    int rate=std::atoi (env ("DAWLAB_EDITOR_RATE").c_str ());
    auto settings = fs::path (env ("XDG_CONFIG_HOME"));
    if (!settings.is_absolute () && fs::path (env ("HOME")).is_absolute ())
        settings=fs::path (env ("HOME")) / ".config";
    auto position = env ("DAWLAB_EDITOR_CASCADE");
    auto zoom = env ("DAWLAB_EDITOR_SCALE");
    int step = position.size ()==1 && position[0]>='0' && position[0]<='7' ? position[0]-'0' : 0;
    if (display_name.empty ()) return 3;
    Profile profile (false);
    // Keep only LSP UI preferences (including its first-run notice)
    // across editor processes. Never reuse the system Ardour profile.
    if (spec->lsp && settings.is_absolute ()) {
        auto folder=settings/"daw-lab"/"lsp-plugins";
        std::error_code ec;
        fs::create_directories (folder,ec);
        if (!ec && fs::canonical (folder,ec)==folder)
            fs::create_directory_symlink (folder,fs::path (profile.dir)/"lsp-plugins",ec);
    }
    setenv ("DISPLAY",display_name.c_str (),1);
    if (!authority.empty ()) setenv ("XAUTHORITY",authority.c_str (),1);
    if (!XInitThreads ()) return 4;
    Runtime runtime;
    Owner ui;
    include_vst3_index (fs::canonical ("/proc/self/exe").parent_path ());
    // Do not call PluginManager::refresh in an editor process. In
    // particular, it can also instantiate unrelated LADSPA modules.
    auto file = ARDOUR::vst3_valid_cache_file (spec->module ());
    XMLTree index;
    if (file.empty () || !index.read (file) || !index.root () ||
        index.root ()->name () != "VST3Cache" || attr (*index.root (),"module") != spec->module ())
        return 5;
    bool valid = false;
    for (auto item : index.root ()->children ()) {
        if (item->name () == "VST3Info" && attr (*item,"uid") == uid &&
            attr (*item,"vendor") == spec->vendor () && attr (*item,"n_inputs") == std::to_string (spec->channels) &&
            attr (*item,"n_outputs") == std::to_string (spec->channels)) valid = true;
    }
    if (!valid) return 5;
    Display* display = XOpenDisplay (nullptr);
    if (!display) return 6;
    auto window = XCreateSimpleWindow (display,DefaultRootWindow (display),80+step*38,90+step*42,
                                       400,400,0,0,0x292929);
    std::string title = std::string (spec->lsp ? spec->name : "RNNoise") + " · VST3 · " + label + (spec->lsp ? "" : " · Регуляторы без статистики");
    XStoreName (display,window,title.c_str ());
    XChangeProperty (display,window,XInternAtom (display,"_NET_WM_NAME",False),
                     XInternAtom (display,"UTF8_STRING",False),8,PropModeReplace,
                     reinterpret_cast<const unsigned char*> (title.data ()),title.size ());
    Atom close = XInternAtom (display,"WM_DELETE_WINDOW",False);
    XSetWMProtocols (display,window,&close,1);
    XSelectInput (display,window,StructureNotifyMask | KeyPressMask | FocusChangeMask);
    // JUCE looks up these ICCCM/EWMH atoms with only_if_exists and
    // queries WM_STATE even when no WM has created it yet (BadAtom).
    // Intern the names, without writing properties or impersonating a WM.
    for (auto k : {"WM_TAKE_FOCUS","WM_CHANGE_STATE","WM_STATE","_NET_WM_PING",
                   "_NET_WM_WINDOW_TYPE","_NET_WM_STATE","_NET_WM_STATE_HIDDEN"})
        XInternAtom (display,k,False);
    XSync (display,False);
    auto module = ARDOUR::VST3PluginModule::load (spec->module ());
    if (!module || !module->factory ()) return 7;
    // Same Linux host context as VST3PluginInfo::load, including IRunLoop.
    FUnknownPtr<IPluginFactory3> factory (module->factory ());
    if (factory) factory->setHostContext (HostApplication::getHostContext ());
    VstControls controls;
    VST3PI plug (module,uid);
    if (spec->lsp && plug.n_audio_inputs ()==spec->channels && plug.n_audio_outputs ()==spec->channels &&
        spec->channels<=2 && rate>=8000 && rate<=384000) {
        plug.context ().sampleRate=rate;
        std::vector<bool> channels (spec->channels,true);
        plug.enable_io (channels,channels,true);
        controls.local_curve=plug.set_block_size (1024) && plug.activate ();
        controls.refresh=12;
        if (controls.local_curve && plug.component_messages ())
            plug.component_messages ()->set_display_tap (&controls.remote);
    }
    auto ports=plug.parameter_count ();
    if (!ports || ports>512 || (!spec->lsp && ports<4)) return 8;
    for (uint32_t p=0; p<ports; ++p) {
        ARDOUR::ParameterDescriptor desc;
        plug.get_parameter_descriptor (p,desc);
        controls.ranges.emplace_back (desc.lower,desc.upper);
    }
    PBD::ScopedConnection edits, resize;
    plug.OnResizeView.connect_same_thread (resize,[&] (int w,int h) { controls.resize (w,h); });
    auto view = plug.view ();
    if (!view) return 9;
    {
        FUnknownPtr<Presonus::IPlugInViewScaling> scaling (view);
        if (scaling) scaling->setContentScaleFactor (std::clamp (std::atof (zoom.c_str ()),1.,3.));
    }
    if (view->attached (reinterpret_cast<void*> (window),kPlatformTypeX11EmbedWindowID)!=kResultOk) return 10;
    ViewRect rect;
    if (view->getSize (&rect) == kResultOk) controls.resize (rect.getWidth (),rect.getHeight ());
    controls.flush (display,window);
    XMapRaised (display,window);
    XFlush (display);
    plug.OnParameterChange.connect_same_thread (edits,[&] (VST3PI::ParameterChange t,uint32_t p,float v) {
        controls.change (t,p,v);
    });
    if (send (0,"ready",5,MSG_NOSIGNAL)!=5) return 11;
    bool running = true;
    while (running) {
        for (int n=0; n<128 && XPending (display); ++n) {
            XEvent event {};
            XNextEvent (display,&event);
            if ((event.type==ClientMessage && static_cast<Atom> (event.xclient.data.l[0])==close) ||
                event.type==DestroyNotify || (event.type==KeyPress && XLookupKeysym (&event.xkey,0)==XK_Escape))
                running = false;
            if (event.type==FocusIn || event.type==FocusOut) view->onFocus (event.type==FocusIn);
        }
        bool raise = false;
        if (!running || !controls.receive (plug,raise)) break;
        if (raise) {
            XMapRaised (display,window);
            XEvent ev {};
            ev.xclient.type=ClientMessage;
            ev.xclient.window=window;
            ev.xclient.message_type=XInternAtom (display,"_NET_ACTIVE_WINDOW",False);
            ev.xclient.format=32;
            ev.xclient.data.l[0]=1;
            XSendEvent (display,DefaultRootWindow (display),False,
                        SubstructureRedirectMask | SubstructureNotifyMask,&ev);
            XFlush (display);
        }
        controls.draw_curve (plug);
        ui.pump ();
        for (int n=0; n<32 && g_main_context_iteration (nullptr,FALSE); ++n) {}
        controls.flush (display,window);
        pollfd fds[]={{ConnectionNumber (display),POLLIN,0},{0,POLLIN,0}};
        poll (fds,2,10);
        if (fds[1].revents & (POLLERR | POLLHUP)) break;
    }
    edits.disconnect ();
    resize.disconnect ();
    if (controls.local_curve && plug.component_messages ()) plug.component_messages ()->set_display_tap (nullptr);
    plug.close_view ();
    if (controls.local_curve) plug.deactivate ();
    XDestroyWindow (display,window);
    XCloseDisplay (display);
    return 0;
}
} // namespace
