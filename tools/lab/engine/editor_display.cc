// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-16. Private surface for XEmbed plug-ins on Wayland or X11. This
// process only opens the server it started. No desktop capture or global
// input injection. stdin is a pipe from the UI, never the automation bus.
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XTest.h>
#ifdef DAWLAB_XDAMAGE
#include <X11/extensions/Xdamage.h>
#endif
#include <chrono>
#include <cerrno>
#include <sys/prctl.h>
#include <sys/random.h>
#include <sys/wait.h>
#include <poll.h>
#include <fcntl.h>
#include <unistd.h>
#include <algorithm>
#include <csignal>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <string>
#include <vector>
namespace fs=std::filesystem;
static bool prepare_composite(Display*);
struct Server {
    pid_t pid=-1;
    ~Server() {
        if(pid>0) {
            kill(pid,SIGTERM);
            while(waitpid(pid,nullptr,0)<0 && errno==EINTR) {}
        }
    }
    Display* open(const char* auth,bool inserts) {
        // FamilyWild, any display number (assigned by Xvfb -displayfd).
        unsigned char record[44]={255,255,0,0,0,0,0,18};
        memcpy(record+8,"MIT-MAGIC-COOKIE-1",18);
        record[27]=16;
        if(getrandom(record+28,16,0)!=16) return nullptr;
        int file=::open(auth,O_WRONLY|O_EXCL|O_CREAT|O_NOFOLLOW,0600);
        if(file<0) return nullptr;
        bool ok=write(file,record,sizeof(record))==sizeof(record);
        close(file);
        if (!ok) return nullptr;
        auto bin=fs::canonical("/proc/self/exe").parent_path()/"Xvfb";
        if (!fs::is_regular_file(bin)) bin="/usr/bin/Xvfb";
        int fds[2];
        if(pipe(fds)) return nullptr;
        auto owner=getpid();
        pid=fork();
        if(pid<0) { close(fds[0]); close(fds[1]); return nullptr; }
        if(!pid){
            prctl(PR_SET_PDEATHSIG,SIGTERM);
            if(getppid()!=owner) _exit(1);
            close(fds[0]);
            dup2(fds[1],1); close(fds[1]); close(0);
            execl(bin.c_str(),"Xvfb","-displayfd","1","-nolisten","tcp","-auth",auth,
                  "-noreset","-screen","0","2880x1800x24","-dpi","96",nullptr);
            _exit(127);
        }
        close(fds[1]);
        pollfd fd{fds[0],POLLIN,0};
        char num[18]={};
        // Xvfb can still be loading fonts or compiling a keymap when a
        // busy machine reaches its first scheduling deadline. Handle short
        // writes and signals without renewing the overall startup budget.
        using namespace std::chrono;
        const auto until=steady_clock::now()+seconds(10);
        size_t n=0;
        while (n<sizeof(num)-1) {
            auto remaining=duration_cast<milliseconds>(until-steady_clock::now()).count();
            if (remaining<=0) break;
            auto ready=poll(&fd,1,static_cast<int>(remaining));
            if (ready<0 && errno==EINTR) continue;
            if (ready<=0 || !(fd.revents&POLLIN)) break;
            auto got=read(fds[0],num+n,sizeof(num)-1-n);
            if (got<0 && errno==EINTR) continue;
            if (got<=0) break;
            n+=size_t(got);
            if (num[n-1]=='\n') break;
        }
        close(fds[0]);
        if(n<2 || num[n-1]!='\n' || strspn(num,"0123456789")!=n-1) {
            fprintf(stderr,"Xvfb did not send a valid display number within 10 seconds\n");
            return nullptr;
        }
        num[n-1]=0;
        std::string name=std::string(":")+num;
        setenv("XAUTHORITY",auth,1);
        auto d=XOpenDisplay(name.c_str());
        if(!d) return nullptr;
        if(inserts && !prepare_composite(d)) { XCloseDisplay(d); return nullptr; }
        printf("%s\n",name.c_str()); fflush(stdout);
        return d;
    }
};
static int ignore_race(Display*,XErrorEvent*) {return 0;}
struct ScreenView {
    Display* d;
    int x=0,y=0,w=0,h=0;
    Window focus=None;
    std::vector<uint8_t> last{};
#ifdef DAWLAB_XDAMAGE
    Damage damage=None;
    int event_base=0;
    std::chrono::steady_clock::time_point sampled{};
    void watch() {
        int error=0;
        if(!XDamageQueryExtension(d,&event_base,&error)) return;
        XSelectInput(d,DefaultRootWindow(d),SubstructureNotifyMask);
        damage=XDamageCreate(d,DefaultRootWindow(d),XDamageReportNonEmpty);
    }
    // Static UIs need no pixel readback. Some accelerated surfaces don't
    // publish every damage event, so periodically verify their contents.
    bool dirty() {
        if(!damage) return true;
        bool changed=false;
        while(XPending(d)) {
            XEvent event;
            XNextEvent(d,&event);
            if(event.type==event_base+XDamageNotify || event.type==MapNotify ||
               event.type==UnmapNotify || event.type==ConfigureNotify) changed=true;
        }
        auto now=std::chrono::steady_clock::now();
        if(!changed && now-sampled<std::chrono::milliseconds(250)) return false;
        XDamageSubtract(d,damage,None,None);
        sampled=now;
        return true;
    }
#endif
    void frame(bool force) {
#ifdef DAWLAB_XDAMAGE
        if(!dirty() && !force) {
            uint32_t same[2]={0,0};
            fwrite(same,1,sizeof(same),stdout);
            fflush(stdout);
            return;
        }
#endif
        Window root=DefaultRootWindow(d),unused,*list=nullptr;
        unsigned n=0;
        int l=2880,t=1800,r=0,b=0;
        Window active=None;
        if(XQueryTree(d,root,&unused,&unused,&list,&n)) {
            for(unsigned i=0;i<n;++i) {
                XWindowAttributes a{};
                if(!XGetWindowAttributes(d,list[i],&a) || a.map_state!=IsViewable ||
                   a.c_class==InputOnly || a.width<8 || a.height<8 || a.x>=2880 || a.y>=1800 ||
                   a.x+a.width<=0 || a.y+a.height<=0) continue;
                if(!a.override_redirect) active=list[i];
                l=std::min(l,a.x);t=std::min(t,a.y);r=std::max(r,a.x+a.width);b=std::max(b,a.y+a.height);
            }
            if(list) XFree(list);
        }
        if(active!=None && active!=focus) {
            XSetInputFocus(d,active,RevertToParent,CurrentTime);
            focus=active;
        }
        x=std::max(0,l); y=std::max(0,t);
        int width=std::min(r,2880)-x, height=std::min(b,1800)-y;
        XImage* image=nullptr;
        if(width>0 && height>0) image=XGetImage(d,root,x,y,width,height,AllPlanes,ZPixmap);
        uint32_t header[2]={0,0};
        if(image && image->bits_per_pixel==32 && image->bytes_per_line==width*4) {
            auto bytes=reinterpret_cast<unsigned char*>(image->data);
            size_t len=width*height*4;
            if(force || width!=w || height!=h || last.size()!=len || memcmp(last.data(),bytes,len)) {
                w=width; h=height;
                last.assign(bytes,bytes+len);
                for(size_t i=3;i<len;i+=4) bytes[i]=255; // GPUI uses BGRA
                header[0]=w; header[1]=h;
            }
        } else {
            header[1]=1; // waiting for first map, or child closed
            last.clear();
        }
        fwrite(header,1,8,stdout);
        if(header[0]) fwrite(image->data,1,w*h*4,stdout);
        fflush(stdout);
        if(image) XDestroyImage(image);
    }
};
#include "editor_surfaces.inc.h"
int main(int argc,char** argv){
    bool inserts=argc==3 && !strcmp(argv[2],"--inserts");
    if(argc!=2 && !inserts) return 2;
    signal(SIGPIPE,SIG_IGN);
    Server server;
    Display* d=server.open(argv[1],inserts);
    if(!d) return 3;
    XSetErrorHandler(ignore_race);
    if (inserts) {
        serve_inserts(d);
        XCloseDisplay(d);
        return 0;
    }
    ScreenView screen{d};
#ifdef DAWLAB_XDAMAGE
    screen.watch();
#endif
    char line[120];
    while(fgets(line,sizeof(line),stdin)){
        int a=0,b=0;
        switch(line[0]){
        case 'f': screen.frame(line[1]=='!'); break;
        case 'm':
            if(sscanf(line+1,"%d %d",&a,&b)==2)
                XTestFakeMotionEvent(d,-1,std::clamp(screen.x+a,0,2879),std::clamp(screen.y+b,0,1799),0);
            break;
        case 'b':
            if(sscanf(line+1,"%d %d",&a,&b)==2 && a>=1 && a<=7)
                XTestFakeButtonEvent(d,a,b!=0,0);
            break;
        case 'k':
            if(sscanf(line+1,"%d %d",&a,&b)==2 && a>0 && a<=65535) {
                auto k=XKeysymToKeycode(d,a);
                if(k) XTestFakeKeyEvent(d,k,b!=0,0);
            }
            break;
        }
        XFlush(d);
        if(ferror(stdout)) break;
    }
    XCloseDisplay(d);
}
