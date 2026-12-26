// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-06. One-way, same-machine display protocol for the admitted LSP
// modules. Never serialize general IMessage objects, audio or UI commands.
#pragma once
#include "ardour/vst3_plugin.h"
#include <array>
#include <atomic>
#include <cmath>
#include <cstring>
#include <memory>

namespace LspDisplay {
using Attr = Steinberg::HostAttribute;
using Message = Steinberg::HostMessage;
using Proxy = Steinberg::ConnectionProxy;
constexpr unsigned capacity = 49152;
constexpr unsigned slots = 16;
constexpr uint32_t magic = 0x3350534c; // LSP3
static bool name_char (unsigned c) {
    return (c>='0' && c<='9') || (c>='a' && c<='z') ||
           (c>='A' && c<='Z') || c=='_' || c=='-';
}

struct Packet {
    std::array<unsigned char,capacity> bytes;
    unsigned used=0;
    char tag[64]={};
    bool append (const void* src,unsigned n) {
        if (n>capacity-used) return false;
        if (n) memcpy (bytes.data ()+used,src,n);
        used+=n;
        return true;
    }
    template<class T> bool add (T value) { return append (&value,sizeof (value)); }
    bool name (const char* s,unsigned n) {
        if (!n || n>=sizeof tag) return false;
        for (unsigned i=0;i<n;++i) if (!name_char (s[i])) return false;
        return add<uint8_t> (n) && append (s,n);
    }
    bool pack (Message const& message,bool mesh) {
        auto attrs=message.attributes_if_present ();
        if (!attrs || attrs->items ().empty () || attrs->items ().size ()>256) return false;
        auto const& items=attrs->items ();
        used=0;
        tag[0]=0;
        add (magic);
        add<uint8_t> (mesh ? 1:0);
        if (!mesh) {
            add<uint16_t> (items.size ());
            for (auto const& entry:items) {
                auto a=entry.second;
                if (!a || a->getType ()!=Attr::kFloat || !std::isfinite (a->floatValue ()) ||
                    entry.first.size ()>63 || !name (entry.first.data (),entry.first.size ()) ||
                    !add (a->floatValue ())) return false;
            }
            return true;
        }
        // Only a named set of equal-length native float arrays.
        unsigned buffers=0,points=0;
        bool native=false;
        Attr* vectors[16]={};
        for (auto const& entry:items) {
            auto a=entry.second;
            if (!a) return false;
            auto const& key=entry.first;
            if (key=="id" && a->getType ()==Attr::kString) {
                Steinberg::uint32 n=0;
                auto p=a->stringValue (n);
                if (!p || !n || n>=sizeof tag) return false;
                for (unsigned i=0;i<n;++i) {
                    if (!name_char (p[i])) return false;
                    tag[i]=char (p[i]);
                }
                tag[n]=0;
            } else if (key=="buffers" && a->getType ()==Attr::kInteger) {
                if (a->intValue ()<=0 || a->intValue ()>16) return false;
                buffers=a->intValue ();
            } else if (key=="items" && a->getType ()==Attr::kInteger) {
                if (a->intValue ()<=0 || a->intValue ()>8192) return false;
                points=a->intValue ();
            } else if (key=="endian" && a->getType ()==Attr::kInteger) {
                native=a->intValue ()==0;
            } else if (a->getType ()==Attr::kBinary && (key.size ()==7 || key.size ()==8) &&
                       key.compare (0,5,"data[")==0 && key.back ()==']') {
                unsigned i=0;
                for (unsigned c=5;c+1<key.size ();++c) {
                    if (key[c]<'0' || key[c]>'9') return false;
                    i=10*i+key[c]-'0';
                }
                if (i>=16 || vectors[i]) return false;
                vectors[i]=a;
            } else return false;
        }
        if (!native || !buffers || !points || items.size ()!=buffers+4 ||
            !name (tag,strlen (tag)) || !add<uint8_t> (buffers) || !add<uint16_t> (points)) return false;
        for (unsigned i=0;i<buffers;++i) {
            if (!vectors[i]) return false;
            Steinberg::uint32 n=0;
            auto data=vectors[i]->binaryValue (n);
            if (!data || n!=points*sizeof(float) || !append (data,n)) return false;
        }
        return true;
    }
};

// Plugin callbacks never wait, allocate, perform I/O or call the UI.
// The producer flag drops reentrant/concurrent notifications. The owner
// drains at most one ring per poll, coalescing by mesh name before encoding.
struct Tap final : Proxy::DisplayTap {
    std::array<Packet,slots> ring;
    std::atomic<unsigned> head {0}, tail {0};
    std::atomic_flag producer=ATOMIC_FLAG_INIT;
    bool forward (Message const& message,const char* id) noexcept override {
        if (!id) return true;
        bool mesh=!strcmp (id,"Mesh");
        if (!mesh && strcmp (id,"Meters")) return true;
        if (producer.test_and_set (std::memory_order_acquire)) return true;
        unsigned p=head.load (std::memory_order_relaxed);
        unsigned next=(p+1)%slots;
        if (next!=tail.load (std::memory_order_acquire) && ring[p].pack (message,mesh))
            head.store (next,std::memory_order_release);
        producer.clear (std::memory_order_release);
        return true;
    }
    void drain (nlohmann::json& out) {
        std::map<std::string,Packet const*> latest;
        unsigned end=head.load (std::memory_order_acquire);
        for (unsigned i=tail.load ();i!=end;i=(i+1)%slots) latest[ring[i].tag]=&ring[i];
        unsigned budget=196608;
        out["graphs"]=nlohmann::json::array ();
        for (auto const& item:latest) {
            auto const& p=*item.second;
            if (p.used>budget) continue;
            std::unique_ptr<gchar,decltype (&g_free)> encoded (g_base64_encode (p.bytes.data (),p.used),g_free);
            out["graphs"].push_back (encoded.get ());
            budget-=p.used;
        }
        tail.store (end,std::memory_order_release);
    }
};

struct Source {
    std::shared_ptr<ARDOUR::VST3Plugin> plugin;
    std::unique_ptr<Tap> tap;
    ~Source () { stop (); }
    void stop () {
        if (plugin) {
            if (auto* cp=plugin->component_messages ()) {
                cp->set_display_tap (nullptr);
                Message off;
                off.setMessageID ("UIDeactivate");
                cp->display_to_source (off);
            }
            plugin.reset ();
            tap.reset ();
        }
    }
    void poll (std::shared_ptr<ARDOUR::VST3Plugin> const& p,nlohmann::json& out) {
        if (!p || !p->component_messages ()) { stop (); return; }
        if (p!=plugin) {
            stop ();
            plugin=p;
            tap=std::make_unique<Tap> ();
            auto* cp=p->component_messages ();
            cp->set_display_tap (tap.get ());
            Message on;
            on.setMessageID ("UIActivate");
            cp->display_to_source (on);
        }
        tap->drain (out);
    }
};

// Decoding is confined to the editor process. The numeric format has
// no command tag and no path or module field. Only validated native
// floats and short ASCII port names reach the display controller.
struct Reader {
    unsigned char const* data;
    unsigned left;
    template<class T> bool read (T& v) {
        if (left<sizeof v) return false;
        memcpy (&v,data,sizeof v);
        data+=sizeof v;
        left-=sizeof v;
        return true;
    }
    bool name (std::string& out) {
        uint8_t n=0;
        if (!read (n) || n==0 || n>=64 || left<n) return false;
        for (unsigned i=0;i<n;++i) if (!name_char (data[i])) return false;
        out.assign (reinterpret_cast<char const*> (data),n);
        data+=n;
        left-=n;
        return true;
    }
    bool unpack (Message& m) {
        uint32_t sig=0;
        uint8_t kind=0;
        if (left>capacity || !read (sig) || sig!=magic || !read (kind) || kind>1) return false;
        m.setMessageID (kind?"Mesh":"Meters");
        auto a=m.getAttributes ();
        std::string id;
        if (kind==0) {
            uint16_t n=0;
            if (!read (n) || n==0 || n>256) return false;
            for (unsigned i=0;i<n;++i) {
                double d=0;
                if (!name (id) || !read (d) || !std::isfinite (d)) return false;
                a->setFloat (id.c_str (),d);
            }
            return left==0;
        }
        uint8_t buffers=0;
        uint16_t points=0;
        if (!name (id) || !read (buffers) || !read (points) || buffers==0 || buffers>16 ||
            points==0 || points>8192 || left!=buffers*points*sizeof(float)) return false;
        std::basic_string<Steinberg::Vst::TChar> port (id.begin (),id.end ());
        a->setString ("id",port.c_str ());
        a->setInt ("endian",0);
        a->setInt ("buffers",buffers);
        a->setInt ("items",points);
        for (unsigned i=0;i<buffers;++i) {
            auto start=data;
            for (unsigned k=0;k<points;++k) {
                float v;
                if (!read (v) || !std::isfinite (v)) return false;
            }
            a->setBinary (("data["+std::to_string (i)+"]").c_str (),start,sizeof(float)*points);
        }
        return !left;
    }
};

struct Remote final : Proxy::DisplayTap {
    std::atomic<bool> active {false};
    gint64 expires=0;
    unsigned received=0;
    bool forward (Message const&,const char* id) noexcept override {
        // The helper has no programme signal. Do not mix its idle meters
        // with measured values from the actual session.
        return !active.load () || !id || (strcmp (id,"Meters") && strcmp (id,"Mesh"));
    }
    void deliver (Proxy* cp,void const* bytes,unsigned n) {
        Message m;
        Reader r {static_cast<unsigned char const*> (bytes),n};
        if (!cp || !r.unpack (m)) return;
        expires=g_get_monotonic_time ()+1000000;
        active.store (true);
        if (cp->display_to_destination (m)) ++received;
    }
    bool live () {
        if (active.load () && g_get_monotonic_time ()>=expires) active.store (false);
        return active.load ();
    }
};
} // namespace LspDisplay
