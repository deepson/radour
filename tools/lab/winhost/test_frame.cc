// SPDX-License-Identifier: GPL-3.0-or-later
#include <asio/local/connect_pair.hpp>
#include <asio/local/stream_protocol.hpp>
#include <cassert>
#include <cstring>
#include <thread>
#include <vector>
#include "src/common/communication/dawlab_frame.h"
#include "src/plugin/bridges/supervision.h"

int main() {
    using Socket=asio::local::stream_protocol::socket;
    asio::io_context ctx;
    // Independent wire-v1 fixture. Even an expired caller must read a
    // complete reply already in the socket, without extending its deadline.
    static_assert(sizeof(dawlab::Header)==16 && dawlab::initial==176);
    for (bool v3 : {false,true}) {
        Socket a(ctx), b(ctx);
        asio::local::connect_pair(a,b);
        std::array<unsigned char,192> wire{0x44,0x41,0x57,0x4c,0x42,1};
        if (v3) { wire[8]=3; wire[16]=0x23; wire[17]=0x45; wire[18]=0x67; }
        asio::write(b,asio::buffer(wire));
        dawlab::Deadline outer(0);
        const auto limit=dawlab::deadline_ns;
        dawlab::Deadline inner(2000000000);
        bool late=true;
        std::vector<uint8_t> data{0x23,0x45,0x67};
        if (v3) {
            dawlab::send(a,data,data.size());
            assert(dawlab::receive(a,data,&late)==3);
            assert(std::equal(data.begin(),data.end(),wire.begin()+16));
        } else {
            assert(dawlab::exchange_ack(a.native_handle(),data.data(),data.size(),&late));
            wire[8]=3; wire[16]=0x23; wire[17]=0x45; wire[18]=0x67;
        }
        assert(!late && dawlab::deadline_ns==limit);
        std::array<unsigned char,192> request{};
        asio::read(b,asio::buffer(request));
        assert(wire==request && b.available()==0);
    }
    Socket tx(ctx), rx(ctx);
    asio::local::connect_pair(tx,rx);
    const size_t lengths[]={0,1,16,dawlab::initial-1,dawlab::initial,
                            dawlab::initial+1,8192,1<<20,3,0};
    std::thread writer([&]() {
        for (auto size:lengths) {
            std::vector<uint8_t> v(size+7,255);
            for (size_t i=0;i<size;++i) v[i]=uint8_t(i*17);
            dawlab::send(tx,v,size);
        }
        // Split a frame into byte-sized writes, then corrupt its version.
        std::array<unsigned char,192> bytes{};
        dawlab::Header hdr{dawlab::magic,1};
        std::memcpy(bytes.data(),&hdr,sizeof(hdr));
        bytes[sizeof(hdr)]=43;
        for(auto& b:bytes) asio::write(tx,asio::buffer(&b,1));
        bytes[0]^=1;
        asio::write(tx,asio::buffer(bytes));
        tx.close();
    });
    std::vector<uint8_t> v;
    for (auto size:lengths) {
        auto actual=dawlab::receive(rx,v);
        assert(actual==size && v.size()==size);
        for (size_t i=0;i<size;++i) assert(v[i]==uint8_t(i*17));
    }
    assert(dawlab::receive(rx,v)==1 && v[0]==43);
    bool rejected=false;
    try { dawlab::receive(rx,v); } catch(const std::runtime_error&) { rejected=true; }
    assert(rejected);
    writer.join();

    // Exercise both the stream reader and the bounded native DSP exchange.
    for (auto size : {dawlab::maximum + 1, dawlab::initial + uint64_t(2)}) {
        Socket a(ctx), b(ctx);
        asio::local::connect_pair(a,b);
        dawlab::Header head{dawlab::magic,size};
        std::array<unsigned char,192> bytes{};
        std::memcpy(bytes.data(),&head,sizeof(head));
        asio::write(a,asio::buffer(bytes));
        a.close();
        rejected=false;
        try {
            dawlab::Deadline timeout(50000000);
            dawlab::receive(b,v);
        } catch (const std::runtime_error&) { rejected=true; }
        assert(rejected);
    }
    for (int scenario=0; scenario<5; ++scenario) {
        Socket a(ctx), b(ctx);
        asio::local::connect_pair(a,b);
        std::array<unsigned char,192> bytes{};
        dawlab::Header head{dawlab::magic,uint64_t(scenario==1)};
        if (scenario==2) head[0]^=1;
        std::memcpy(bytes.data(),&head,sizeof(head));
        if (scenario==3) b.close();
        else if (scenario==4) asio::write(b,asio::buffer(bytes,17)); // peer stalls mid-frame
        else for (auto& byte:bytes) asio::write(b,asio::buffer(&byte,1));
        uint8_t sample=23;
        dawlab::Deadline timeout(5000000);
        const auto start=dawlab::monotonic_ns();
        assert(dawlab::exchange_ack(a.native_handle(),&sample,1)==(scenario==0));
        if (!scenario) assert(dawlab::receive(b,v)==1 && v[0]==sample);
        if (scenario==4) assert(dawlab::monotonic_ns()-start>=4000000);
    }
    {
        dawlab::Health first, second;
        first.fail();
        first.fail();
        assert(first.failed && !second.failed && dawlab::failed_instances==1);
    }
    assert(dawlab::failed_instances==0);

    // A completely late ACK may be drained exactly once before reusing
    // SHM. Neither a partial frame nor a broken peer is recoverable.
    for (int scenario=0; scenario<4; ++scenario) {
        Socket a(ctx), b(ctx);
        asio::local::connect_pair(a,b);
        std::array<unsigned char,192> bytes{};
        dawlab::Header head{dawlab::magic,0};
        std::memcpy(bytes.data(),&head,sizeof(head));
        if (scenario==1) asio::write(b,asio::buffer(bytes,17));
        if (scenario==2) b.close();
        bool pending=true;
        uint8_t sample=1;
        {
            dawlab::Deadline timeout(1000000);
            assert(!dawlab::exchange_ack(a.native_handle(),&sample,1,&pending));
            assert(pending==(scenario==0 || scenario==3));
        }
        if (!pending) continue;
        if (!scenario) asio::write(b,asio::buffer(bytes));
        dawlab::Deadline immediate(0);
        assert(dawlab::read_ack(a.native_handle())==(scenario==0));
        assert(!dawlab::read_ack(a.native_handle()));
    }
    // VST3 true timeouts may leave one unread, short response. Discard
    // precisely that frame, never a partial frame or the next reply.
    for (int scenario=0; scenario<7; ++scenario) {
        using Result=dawlab::ProcessResult;
        Socket a(ctx), b(ctx);
        asio::local::connect_pair(a,b);
        const int fd=a.native_handle();
        dawlab::ProcessGate gate;
        assert(gate.ready(fd,true)==Result::complete);
        bool late=false;
        {
            dawlab::Deadline timeout(1000000);
            assert(!dawlab::receive(a,v,&late) && late);
        }
        gate.sent(Result::pending);
        assert(gate.ready(fd,true)==Result::pending);
        std::array<unsigned char,192> bytes{};
        dawlab::Header head{dawlab::magic,12};
        if (scenario==2) head[0]^=1;
        if (scenario==3) head[1]=0;
        if (scenario==4) head[1]=dawlab::initial+1;
        std::memcpy(bytes.data(),&head,sizeof(head));
        if (scenario==5) asio::write(b,asio::buffer(bytes,17));
        else if (scenario==6) b.close();
        else asio::write(b,asio::buffer(bytes));
        if (scenario<=1) {
            std::vector<uint8_t> next(13,123);
            dawlab::send(b,next,next.size());
            assert(gate.ready(fd,scenario==0)==Result::complete);
            assert(gate.ready(fd,true)==Result::complete);
            dawlab::Deadline timeout(5000000);
            assert(dawlab::receive(a,v,&late)==next.size() && v==next && !late);
        } else {
            assert(gate.ready(fd,true)==Result::broken);
            assert(gate.ready(fd,false)==Result::broken);
        }
    }
    {
        dawlab::ProcessGate gate;
        Socket a(ctx), b(ctx);
        asio::local::connect_pair(a,b);
        gate.sent(dawlab::ProcessResult::pending);
        std::this_thread::sleep_for(std::chrono::milliseconds(52));
        assert(gate.ready(a.native_handle(),true)==dawlab::ProcessResult::broken);
    }
    {
        dawlab::ClientHealth a("mix","prefix"), b("mix","prefix"), c("mix","other");
        dawlab::ClientHealth d("other","prefix"), e(std::nullopt,"prefix");
        a.late(1000000000);
        assert(b.defer() && !c.defer() && !d.defer() && !e.defer());
        assert(!b.lost());
        a.fail();
        assert(b.lost() && !c.lost() && !d.lost() && !e.lost());
        assert(dawlab::failed_instances==2);
    }
    assert(!dawlab::ClientHealth("mix","prefix").lost() && dawlab::failed_instances==0);
    // Budget the actual configured quantum. Verify uses a separate worker.
    setenv("DAWLAB_HOST_LIVE", "1", 1);
    dawlab::Budget audio;
    for (auto block : {64, 128, 256, 512, 1024, 2048}) {
        audio.configure(48000, block);
        const auto limit = int64_t(block)*900000000/48000;
        assert(audio.audio_ns()==limit && audio.audio_ns(true)==audio.offline_ns);
        for (bool playing : {false,true}) {
            for (bool recording : {false,true}) {
                dawlab::AudioWindow w(audio,false,playing,recording);
                const int64_t capture = block==64 ? 733333 : block==128 ? 2066666 :
                    block==256 ? 4733333 : limit;
                assert(w.soft==(recording ? capture : limit));
                assert(w.hard==(recording ? capture : playing ? std::max<int64_t>(limit,19200000) : limit));
                assert(dawlab::AudioWindow(audio,true,playing,recording).hard==audio.offline_ns);
            }
        }
    }
    audio.configure(96000,0);
    assert(audio.audio_ns()==19200000);
    audio.configure(96000,64);
    assert(dawlab::AudioWindow(audio,false,true,true).hard==333333);
    audio.configure(8000,1048576);
    assert(audio.audio_ns()==50000000);
    audio.configure(48000,128);
    {
        dawlab::AudioDeadline call({audio,false,true,false});
        assert(dawlab::deadline_ns >= call.started + 19200000);
        std::this_thread::sleep_for(std::chrono::milliseconds(4));
        call.received();
        assert(dawlab::late_replies==1 && dawlab::skipped_calls==0);
    }
    assert(dawlab::deadline_ns==0);
    dawlab::skip_audio();
    assert(dawlab::skipped_calls==1 && dawlab::late_replies==1);
    unsetenv("DAWLAB_HOST_LIVE");
    assert(dawlab::Budget{}.audio_ns()==dawlab::Budget::offline_ns);
    assert(dawlab::AudioWindow(dawlab::Budget{},false,true,false).hard==audio.offline_ns);
    assert(dawlab::AudioWindow(dawlab::Budget{},false,true,true).hard==audio.offline_ns);
}
