// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-06. Synthetic protocol tests independent of the installed LSP binary.
#include <nlohmann/json.hpp>
#include "vst3_display.h"
#include <iostream>
#include <thread>
#include <limits>
#include <cstdlib>

using namespace LspDisplay;
static void check (bool ok) {
    if (!ok) std::abort ();
}
static void validate (Packet& packet) {
    for (unsigned cut=0;cut<=packet.used+1;++cut) {
        Reader r {packet.bytes.data (),cut};
        Message out;
        check (r.unpack (out)==(cut==packet.used));
    }
}

int main () {
    Message meter,mesh;
    auto values=meter.getAttributes ();
    values->setFloat ("ilm",0.125);
    values->setFloat ("olm",0.375);
    Packet p;
    check (p.pack (meter,false));
    validate (p);
    Message out;
    Reader r {p.bytes.data (),p.used};
    check (r.unpack (out) && !strcmp (out.getMessageID (),"Meters"));
    double f=0.;
    check (out.getAttributes ()->getFloat ("olm",f)==Steinberg::kResultTrue && f==.375);
    Message odd;
    odd.getAttributes ()->setFloat ("bad port",0.);
    check (!p.pack (odd,false));
    odd.getAttributes ()->setFloat ("bad port",std::numeric_limits<double>::quiet_NaN ());
    check (!p.pack (odd,false));

    auto a=mesh.getAttributes ();
    Steinberg::Vst::TChar name[]={'e','n','v',0};
    float line[]={0.f,1.f,2.f};
    a->setString ("id",name);
    a->setInt ("endian",0);
    a->setInt ("items",3);
    a->setInt ("buffers",2);
    a->setBinary ("data[0]",line,sizeof line);
    check (!p.pack (mesh,true));
    a->setBinary ("data[1]",line,sizeof line);
    check (p.pack (mesh,true));
    validate (p);
    Reader test {p.bytes.data (),p.used};
    Message plot;
    check (test.unpack (plot) && !strcmp (plot.getMessageID (),"Mesh"));
    void const* data=nullptr;
    Steinberg::uint32 n=0;
    check (plot.getAttributes ()->getBinary ("data[1]",data,n)==Steinberg::kResultTrue &&
           n==sizeof line && !memcmp (line,data,n));
    float inf=std::numeric_limits<float>::infinity ();
    memcpy (p.bytes.data ()+p.used-4,&inf,4);
    Reader rejected {p.bytes.data (),p.used};
    check (!rejected.unpack (plot));
    a->setInt ("items",8193);
    check (!p.pack (mesh,true));
    a->setInt ("items",3);
    a->setInt ("endian",1);
    check (!p.pack (mesh,true));
    a->setInt ("endian",0);
    auto tap=std::make_unique<Tap> ();
    nlohmann::json j;
    tap->forward (mesh,"ShmState");
    tap->forward (meter,"UIActivate");
    tap->drain (j);
    check (j["graphs"].empty ());
    tap->forward (mesh,"Mesh");
    for (int i=0;i<1000;++i) tap->forward (meter,"Meters");
    tap->drain (j);
    check (j["graphs"].size ()==2);
    tap->drain (j);
    check (j["graphs"].empty ());
    std::atomic<int> done {0};
    auto publish=[&] {
        for (int i=0;i<50000;++i) tap->forward (i%2 ? mesh:meter,i%2 ? "Mesh":"Meters");
        ++done;
    };
    std::thread a1 (publish),a2 (publish);
    do {
        tap->drain (j);
        check (j["graphs"].size ()<=2);
    } while (done.load ()<2);
    a1.join ();
    a2.join ();
    std::cout << "PASS VST3 scalar and mesh roundtrips, truncations, ignored messages and 100000 concurrent notifications\n";
}
