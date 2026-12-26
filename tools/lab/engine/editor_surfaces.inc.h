// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-15/16. One Xvfb per Wine tree. Composite's automatic redirection
// retains even completely obscured windows, including their XEmbed children.
// Only the insert ID set by the engine is accepted, never an external XID.
#include <X11/Xatom.h>
#include <X11/extensions/Xcomposite.h>
#include <chrono>
#include <map>

static bool prepare_composite(Display* d) {
    int event=0,error=0,major=0,minor=0;
    if(!XCompositeQueryExtension(d,&event,&error) ||
       !XCompositeQueryVersion(d,&major,&minor) || (!major && minor<2)) return false;
    XCompositeRedirectSubwindows(d,DefaultRootWindow(d),CompositeRedirectAutomatic);
    XSelectInput(d,DefaultRootWindow(d),SubstructureNotifyMask);
    XSync(d,False);
    return true;
}

namespace {
using Clock=std::chrono::steady_clock;
struct Layer {
    Window window=None;
    std::string slot;
    int x,y,w,h;
    bool popup;
};

struct InsertFrame {
    Window top=None;
    int x=0,y=0,w=0,h=0;
    bool dirty=true;
    Clock::time_point sampled{};
    std::vector<unsigned char> last;
#ifdef DAWLAB_XDAMAGE
    Damage damage=None;
#endif
};

struct InsertDisplay {
    Display* d;
    Atom tag;
    Window root;
    std::vector<Layer> layers;
    std::map<std::string,InsertFrame> frames;
    std::map<Window,std::string> popups;
    std::string focus,drag;
    int button=0;
    bool rescan=true;
#ifdef DAWLAB_XDAMAGE
    int base=0;
    bool damage;
#endif
    explicit InsertDisplay(Display* display):d(display),
        tag(XInternAtom(d,"_DAWLAB_INSERT",False)),root(DefaultRootWindow(d)) {
#ifdef DAWLAB_XDAMAGE
        int error=0;
        damage=XDamageQueryExtension(d,&base,&error);
#endif
    }

    std::string identify(Window window) const {
        Atom type=None;
        int format=0;
        unsigned long n=0,rest=0;
        unsigned char* text=nullptr;
        std::string key;
        if(XGetWindowProperty(d,window,tag,0,8,False,XA_STRING,&type,&format,&n,&rest,&text)==Success
           && type==XA_STRING && format==8 && n && !rest && n<=20)
            key.assign(reinterpret_cast<char*>(text),n);
        if(text) XFree(text);
        return key;
    }

    std::string transient_owner(Window win) const {
        Window parent=None;
        if(!XGetTransientForHint(d,win,&parent)) return {};
        for(int i=0;i<16 && parent && parent!=root;++i) {
            for(auto const& layer:layers)
                if(layer.window==parent) return layer.slot;
            Window unused,next=None,*children=nullptr;
            unsigned n=0;
            auto ok=XQueryTree(d,parent,&unused,&next,&children,&n);
            if(children) XFree(children);
            if(!ok) break;
            parent=next;
        }
        return {};
    }

    void refresh() {
        while(XPending(d)) {
            XEvent e;
            XNextEvent(d,&e);
#ifdef DAWLAB_XDAMAGE
            if(damage && e.type==base+XDamageNotify) {
                auto id=reinterpret_cast<XDamageNotifyEvent*>(&e)->damage;
                for(auto& item:frames) if(item.second.damage==id) item.second.dirty=true;
                continue;
            }
#endif
            switch(e.type) {
            case UnmapNotify: popups.erase(e.xunmap.window); rescan=true; break;
            case DestroyNotify: popups.erase(e.xdestroywindow.window); rescan=true; break;
            case ConfigureNotify: case ReparentNotify: case MapNotify: rescan=true; break;
            }
        }
        if(!rescan) return;
        layers.clear();
        Window unused,*list=nullptr;
        unsigned n=0;
        if(!XQueryTree(d,root,&unused,&unused,&list,&n)) return;
        std::string front;
        for(unsigned i=0;i<n;++i) {
            XWindowAttributes a{};
            if(!XGetWindowAttributes(d,list[i],&a) || a.map_state!=IsViewable ||
               a.c_class==InputOnly || a.width<8 || a.height<8) continue;
            auto key=identify(list[i]);
            if(!key.empty()) front=key;
            layers.push_back({list[i],key,a.x,a.y,a.width,a.height,key.empty()});
        }
        if(list) XFree(list);
        if(front!=focus) focus.clear();
        // Keep menus/tooltips attached to their origin until unmap. Wine
        // does not always publish WM_TRANSIENT_FOR on override-redirects.
        for(auto& l:layers) if(l.popup) {
            auto& owner=popups[l.window];
            if(owner.empty()) owner=transient_owner(l.window);
            if(owner.empty()) owner=front;
            l.slot=owner;
        }
        for(auto& item:frames) item.second.dirty=true;
        rescan=false;
    }

    void forget(const std::string& slot) {
        auto it=frames.find(slot);
        if(it==frames.end()) return;
#ifdef DAWLAB_XDAMAGE
        if(it->second.damage) XDamageDestroy(d,it->second.damage);
#endif
        if(drag==slot) {
            XTestFakeButtonEvent(d,button,False,0);
            drag.clear();
        }
        if(focus==slot) focus.clear();
        frames.erase(it);
        rescan=true;
    }

    static void report(unsigned w,unsigned h,const void* bytes=nullptr) {
        uint32_t header[2]={w,h};
        fwrite(header,1,sizeof(header),stdout);
        if(bytes) fwrite(bytes,1,size_t(w)*h*4,stdout);
        fflush(stdout);
    }

    void capture(const std::string& slot,bool force) {
        refresh();
        auto top=std::find_if(layers.begin(),layers.end(),[&](auto& l){return !l.popup && l.slot==slot;});
        if(top==layers.end()) {
            forget(slot);
            rescan=true;
            return report(0,1);
        }
        auto& f=frames[slot];
        if(f.top!=top->window) {
#ifdef DAWLAB_XDAMAGE
            if(f.damage) XDamageDestroy(d,f.damage);
            if(damage) f.damage=XDamageCreate(d,top->window,XDamageReportNonEmpty);
#endif
            f.top=top->window;
            force=true;
        }
        int left=top->x,upper=top->y,right=left+top->w,bottom=upper+top->h;
        [[maybe_unused]] bool popup=false;
        for(const auto& l:layers) if(l.slot==slot && l.popup) {
            popup=true;
            left=std::min(left,l.x); upper=std::min(upper,l.y);
            right=std::max(right,l.x+l.w); bottom=std::max(bottom,l.y+l.h);
        }
#ifdef DAWLAB_XDAMAGE
        if(!force && !popup && f.damage && !f.dirty && Clock::now()-f.sampled<std::chrono::milliseconds(250))
            return report(0,0);
        if(f.damage && f.dirty) XDamageSubtract(d,f.damage,None,None);
#endif
        f.dirty=false;
        f.sampled=Clock::now();
        f.x=left; f.y=upper;
        int w=std::clamp(right-left,1,2880),h=std::clamp(bottom-upper,1,1800);
        std::vector<unsigned char> pixels(size_t(w)*h*4,0);
        bool read=false;
        for(const auto& l:layers) {
            if(l.slot!=slot) continue;
            int x=l.x-left,y=l.y-upper;
            int width=std::min(w-x,l.w), height=std::min(h-y,l.h);
            if(width<=0 || height<=0) continue;
            // A resize replaces the backing pixmap. Name it for this
            // read only so frames can't refer to the previous allocation.
            Pixmap p=XCompositeNameWindowPixmap(d,l.window);
            auto img=XGetImage(d,p,0,0,width,height,AllPlanes,ZPixmap);
            XFreePixmap(d,p);
            if(img && img->bits_per_pixel==32) {
                for(int line=0;line<height;++line)
                    memcpy(pixels.data()+4*((y+line)*w+x),img->data+line*img->bytes_per_line,4*width);
                if(!l.popup) read=true;
            }
            if(img) XDestroyImage(img);
        }
        if(!read) {rescan=true;return report(0,1);}
        if(!force && w==f.w && h==f.h && pixels==f.last) return report(0,0);
        f.w=w; f.h=h;
        f.last=pixels;
        for(size_t i=3;i<pixels.size();i+=4) pixels[i]=255;
        report(w,h,pixels.data());
    }

    void input(const std::string& key, char op,int a,int b) {
        if(!drag.empty() && drag!=key) return;
        refresh();
        auto it=frames.find(key);
        if(it==frames.end()) return;
        auto& f=it->second;
        if(focus!=key) {
            // Raise only on actual input. Reading all cards in turn must
            // never move the pointer, switch focus or interrupt a gesture.
            XRaiseWindow(d,f.top);
            for(const auto& l:layers) if(l.popup && l.slot==key) XRaiseWindow(d,l.window);
            XSetInputFocus(d,f.top,RevertToParent,CurrentTime);
            focus=key;
        }
        f.dirty=true;
        if(op=='m') {
            XTestFakeMotionEvent(d,-1,std::clamp(f.x+a,0,2879),std::clamp(f.y+b,0,1799),0);
        } else if(op=='b' && a>=1 && a<=7) {
            if(b) {drag=key; button=a;}
            else if(drag==key && button==a) drag.clear();
            XTestFakeButtonEvent(d,a,b!=0,0);
        } else if(op=='k' && a>0 && a<=65535) {
            auto code=XKeysymToKeycode(d,a);
            if(code) XTestFakeKeyEvent(d,code,b!=0,0);
        }
    }
};
static void serve_inserts(Display* d) {
    InsertDisplay display(d);
    char line[120];
    while(fgets(line,sizeof(line),stdin)) {
        char slot[21]{},op=0;
        int a=0,b=0;
        int n=sscanf(line,"%20[0-9] %c%d %d",slot,&op,&a,&b);
        if(n<2) break;
        if(op=='f') display.capture(slot,n>=3 && a!=0);
        else if(op=='q') display.forget(slot);
        else if(n==4) display.input(slot,op,a,b);
        XFlush(d);
        if(ferror(stdout)) break;
    }
}
} // namespace
