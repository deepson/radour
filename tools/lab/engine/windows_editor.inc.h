// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-15. The bridge owns the remote Windows child, this X11 client owns the
// parent only. Bind to the live insert, including its non-parameter state.
// Geometry follows gtk2_ardour/yabridge_geometry.h, including after WM moves.
#define Region X11Region
#include <X11/Xutil.h>
#include <X11/Xatom.h>
#undef Region
namespace {
// Wine can have a different DPI from the desktop (notably under XWayland).
// Use the explicit user DPI once, not the product of two scale factors.
// Read only the desktop setting, without starting reg.exe or mutating Wine.
static float windows_view_scale (float desktop) {
    std::ifstream input (wine_prefix/"user.reg");
    char line[2048];
    bool section=false;
    for (unsigned n=0; n<4096 && input.getline (line,sizeof(line)); ++n) {
        if (line[0]=='[') section=std::string_view (line).find ("[Control Panel\\\\Desktop]")==0;
        unsigned dpi=0;
        if (section && sscanf (line,"\"LogPixels\"=dword:%8x",&dpi)==1 && dpi>96 && dpi<=384)
            return dpi/96.f;
    }
    return std::clamp (desktop,1.f,4.f);
}
struct WindowsEditor {
    Display* display=nullptr;
    Window top=0, socket=0;
    Atom close_atom=0;
    std::weak_ptr<PluginInsert> owner;
    std::shared_ptr<VST3Plugin> v3;
    std::shared_ptr<VSTPlugin> v2;
    PBD::ScopedConnection resize,parameter,preset;
    // Publish a complete size even if the request comes from a bridge callback.
    struct Size {
        std::atomic<uint64_t> pair {0};
        static bool valid (int w,int h) { return w>=16 && h>=16 && w<=16384 && h<=16384; }
        void set (int w,int h) {
            if (valid (w,h)) pair.store ((uint64_t(w)<<32) | unsigned(h));
        }
    };
    float scale=1.f, min_scale=1.f;
    bool resizable=false, scalable=false;
    int pending_w=0, pending_h=0;
    std::shared_ptr<Size> request=std::make_shared<Size> ();
    bool attached=false;
    int width=480,height=280;
    std::chrono::steady_clock::time_point last {};
    ~WindowsEditor () {
        resize.disconnect ();
        parameter.disconnect (); preset.disconnect ();
        if (v3) v3->close_view ();
        if (v2 && attached) dispatch (effEditClose);
        if (display) {
            if (top) XDestroyWindow (display,top);
            XCloseDisplay (display);
        }
    }
    intptr_t dispatch (int op, intptr_t value=0, void* data=nullptr) {
        auto fx=v2->plugin ();
        return fx->dispatcher (fx,op,0,value,data,0);
    }
    void geometry () {
        XEvent e {};
        auto& c=e.xconfigure;
        c.type=ConfigureNotify;
        c.window=c.event=socket;
        c.width=width; c.height=height;
        Window child;
        if (XTranslateCoordinates (display,socket,DefaultRootWindow (display),0,0,&c.x,&c.y,&child))
            XSendEvent (display,socket,False,StructureNotifyMask,&e);
        XFlush (display);
    }
    void size (int w,int h,bool restore=false) {
        if (!Size::valid (w,h) || (!restore && width==w && height==h)) return;
        width=w; height=h;
        // A fixed VST may still resize itself through IPlugFrame or effSizeWindow.
        if (!resizable && !scalable) {
            XSizeHints hints {};
            hints.flags=PMinSize|PMaxSize;
            hints.min_width=hints.max_width=width;
            hints.min_height=hints.max_height=height;
            XSetWMNormalHints (display,top,&hints);
        }
        XResizeWindow (display,top,w,h);
        XResizeWindow (display,socket,w,h);
        geometry ();
    }
    bool take_request () {
        auto wh=request->pair.exchange (0);
        if (!wh) return false;
        size (int(wh>>32),int(wh&0xffffffffu),true);
        return true;
    }
    bool set_scale (float factor) {
        Steinberg::FUnknownPtr<Presonus::IPlugInViewScaling> scaling (v3->view ());
        if (!scaling || scaling->setContentScaleFactor (factor)!=Steinberg::kResultTrue) return false;
        scale=factor;
        return true;
    }
    void read_size () {
        Steinberg::ViewRect r {};
        auto result=v3->view ()->getSize (&r);
        // getSize itself may have caused a newer resizeView. Ardour has
        // already acknowledged that request with onSize on the VST thread.
        if (take_request ()) return;
        if (result==Steinberg::kResultOk && Size::valid (r.getWidth (),r.getHeight ()))
            size (r.getWidth (),r.getHeight (),true);
        else size (width,height,true);
    }
    void host_resize (int w,int h) {
        if (w==width && h==height) return;
        if (v3 && Size::valid (w,h)) {
            auto view=v3->view ();
            if (resizable) {
                Steinberg::ViewRect rect (0,0,w,h);
                auto ok=view->checkSizeConstraint (&rect);
                if (take_request ()) return;
                if ((ok==Steinberg::kResultTrue || ok==Steinberg::kNotImplemented) &&
                    Size::valid (rect.getWidth (),rect.getHeight ())) {
                    view->onSize (&rect);
                    read_size ();
                    return;
                }
            } else if (scalable) {
                // A fixed layout (e.g. RX) only supports uniform scaling.
                auto x=w/float(width),y=h/float(height);
                float factor=std::clamp (scale*(std::abs(x-1)>std::abs(y-1) ? x : y),min_scale,4.f);
                if (factor!=scale && set_scale (factor)) {
                    read_size ();
                    return;
                }
            }
        }
        size (width,height,true);
    }
    void open (std::shared_ptr<PluginInsert> const& fx,std::string const& channel,int offset,float desktop) {
        owner=fx;
        auto plug=fx->plugin ();
        plug->ParameterChangedExternally.connect_same_thread (parameter,[](uint32_t,float){windows_changed.store (true);});
        plug->PresetDirty.connect_same_thread (preset,[](){windows_changed.store (true);});
        v2=std::dynamic_pointer_cast<VSTPlugin> (plug);
        v3=std::dynamic_pointer_cast<VST3Plugin> (plug);
        require (v3 || (v2 && v2->has_editor ()),"windows_no_editor");
        display=XOpenDisplay (nullptr);
        require (display,"windows_display");
        top=XCreateSimpleWindow (display,DefaultRootWindow (display),140+offset,120+offset,width,height,0,0,0);
        socket=XCreateSimpleWindow (display,top,0,0,width,height,0,0,0);
        auto title=channel+" · "+fx->name ()+" · Windows VST";
        // HOST-16. Class IDs and window titles are shared by duplicate
        // inserts. The stable processor ID survives reordering and renaming.
        auto slot=fx->id ().to_s ();
        XChangeProperty (display,top,XInternAtom (display,"_DAWLAB_INSERT",False),
                         XA_STRING,8,PropModeReplace,
                         reinterpret_cast<unsigned char const*> (slot.data ()),slot.size ());
        XStoreName (display,top,title.c_str ());
        XChangeProperty (display,top,XInternAtom (display,"_NET_WM_NAME",False),XInternAtom (display,"UTF8_STRING",False),
                         8,PropModeReplace,reinterpret_cast<unsigned char const*> (title.data ()),title.size ());
        close_atom=XInternAtom (display,"WM_DELETE_WINDOW",False);
        XSetWMProtocols (display,top,&close_atom,1);
        XSelectInput (display,top,StructureNotifyMask);
        XMapWindow (display,socket);
        XSync (display,False);
        auto ptr=reinterpret_cast<void*> (socket);
        if (v3) {
            auto view=v3->view ();
            require (view,"windows_no_editor");
            v3->OnResizeView.connect_same_thread (resize,[q=request](int w,int h){q->set (w,h);});
            // Some fixed editors continue to lay out controls at the Wine
            // desktop DPI even when their reported canvas shrinks below it.
            min_scale=windows_view_scale (desktop);
            scalable=set_scale (min_scale);
            attached=view->attached (ptr,Steinberg::kPlatformTypeX11EmbedWindowID)==Steinberg::kResultOk;
            require (attached,"windows_no_editor");
            resizable=view->canResize ()==Steinberg::kResultTrue;
            read_size ();
            v3->update_contoller_param ();
        } else {
            v2->VSTSizeWindow.connect_same_thread (resize,[q=request,s=v2->state ()](){q->set (s->width,s->height);});
            int16_t* r=nullptr;
            dispatch (effEditGetRect,0,&r);
            if (r) size (r[3]-r[1],r[2]-r[0]);
            XSync (display,False);
            dispatch (effEditOpen,reinterpret_cast<intptr_t> (display),ptr);
            attached=true;
            r=nullptr;
            dispatch (effEditGetRect,0,&r);
            if (r) size (r[3]-r[1],r[2]-r[0]);
        }
        XMapRaised (display,top);
        geometry ();
    }
    bool pump () {
        auto fx=owner.lock ();
        if (!fx || !fx->get_count () || fx->plugin ().get ()!=(v2 ? static_cast<Plugin*> (v2.get ()) : static_cast<Plugin*> (v3.get ()))) return false;
        for (int n=0;n<64 && XPending (display);++n) {
            XEvent e;
            XNextEvent (display,&e);
            if (e.type==ClientMessage && Atom (e.xclient.data.l[0])==close_atom) return false;
            if (e.type==ConfigureNotify && e.xconfigure.window==top) {
                pending_w=e.xconfigure.width; pending_h=e.xconfigure.height;
                geometry ();
            } else if (e.type==MapNotify) geometry ();
        }
        auto now=std::chrono::steady_clock::now ();
        if (now-last>=30ms) {
            last=now;
            if (v2) dispatch (effEditIdle);
            if (v3) v3->update_contoller_param ();
            // Coalesce a burst of WM events and prefer a plugin-initiated change.
            if (!take_request () && pending_w) host_resize (pending_w,pending_h);
            pending_w=pending_h=0;
        }
        return true;
    }
};
static std::map<std::string,std::unique_ptr<WindowsEditor>> win_editors;
static bool editor_active (std::string const& id) {return win_editors.count (id);}
static void show_windows (std::shared_ptr<PluginInsert> const& fx,std::string const& route,bool open,float desktop) {
    auto id=fx->id ().to_s ();
    if (!open) {win_editors.erase (id); return;}
    auto found=win_editors.find (id);
    if (found!=win_editors.end ()) {
        auto& w=*found->second;
        XMapRaised (w.display,w.top); w.geometry (); return;
    }
    require (win_editors.size ()<8,"editor_limit");
    auto item=std::make_unique<WindowsEditor> ();
    item->open (fx,route,int (win_editors.size ())*32,desktop);
    win_editors.emplace (id,std::move (item));
}
static void close_windows () {win_editors.clear ();}
static void pump_windows () {
    // Faults change the parameter displays even without an editor. Use
    // the same deferred refresh as a native edit, off the audio thread.
    // The owner defers this during a take and publishes after take.finish.
    if (windows_live && windows_used) {
        static gint64 next_check=0;
        static bool previous=false;
        auto now=g_get_monotonic_time ();
        if (now>=next_check) {
            next_check=now+250000;
            bool failed=windows_host_failed ();
            if (failed && !previous) windows_changed.store (true);
            previous=failed;
        }
    }
    if (win_editors.empty ()) return;
    for (int i=0;i<8 && g_main_context_iteration (nullptr,false);++i) {}
    for (auto it=win_editors.begin ();it!=win_editors.end ();)
        if (!it->second->pump ()) {it=win_editors.erase (it); windows_changed.store (true);} else ++it;
}
} // namespace
