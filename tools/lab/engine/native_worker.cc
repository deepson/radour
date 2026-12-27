// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-04/14. Only load the bundled, float-port ACE Reverb. There is no
// request for a path, URI, feature pointer or arbitrary plug-in state.
#include "native_ace.h"
#if __has_include(<lv2/core/lv2.h>)
#include <lv2/core/lv2.h>
#else
#include <lv2/lv2plug.in/ns/lv2core/lv2.h>
#endif
#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>

namespace fs = std::filesystem;
using namespace NativeAce;

static bool ack (uint64_t serial) {
    return send (socket_fd,&serial,sizeof serial,MSG_NOSIGNAL)==sizeof serial;
}

int main (int argc, char**) {
    // EOF on the private socket follows the engine, even when the thread
    // which instantiated this plug-in was only needed for loading.
    if (argc!=1) return 1;
    struct stat s {};
    Start start {};
    if (recv (socket_fd,&start,sizeof start,MSG_TRUNC)!=sizeof start ||
        start.revision!=version || start.bytes!=sizeof (Block) ||
        !(start.rate>=8000 && start.rate<=384000) ||
        fstat (memory_fd,&s) || s.st_size!=sizeof (Block)) return 1;
    auto b=static_cast<Block*> (mmap (nullptr,sizeof (Block),PROT_READ|PROT_WRITE,MAP_SHARED,memory_fd,0));
    close (memory_fd);
    if (b==MAP_FAILED) return 1;
#ifdef LAB_TREE
    auto root=fs::path (LAB_TREE);
#else
    auto root=fs::canonical ("/proc/self/exe").parent_path ()/"ardour";
#endif
    auto bundle=root/"build/libs/LV2/a-reverb.lv2";
    auto library=dlopen ((bundle/"a-reverb.so").c_str (),RTLD_LOCAL|RTLD_NOW);
    if (!library) return 1;
    auto find=reinterpret_cast<LV2_Descriptor_Function> (dlsym (library,"lv2_descriptor"));
    auto p=find ? find (0) : nullptr;
    if (!p || strcmp (p->URI,uri)) return 1;
    LV2_Feature const* features[]={nullptr};
    auto h=p->instantiate (p,start.rate,(bundle.string ()+"/").c_str (),features);
    if (!h) return 1;
    for (unsigned i=0;i<4;++i) p->connect_port (h,i,b->audio[i]);
    p->connect_port (h,4,&b->mix);
    p->connect_port (h,5,&b->room);
    p->connect_port (h,6,&b->enable);
    bool active=false;
    uint64_t serial=0;
    while (ack (serial)) {
        Request r {};
        if (recv (socket_fd,&r,sizeof r,MSG_TRUNC)!=sizeof r ||
            r.serial!=++serial || r.samples>maximum || r.reset>1) break;
        if (!active || r.reset) {
            if (active) p->deactivate (h);
            p->activate (h);
            active=true;
        }
        p->run (h,r.samples);
    }
    if (active) p->deactivate (h);
    p->cleanup (h);
    dlclose (library);
    return 0;
}
